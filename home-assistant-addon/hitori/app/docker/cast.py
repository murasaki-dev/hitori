import json
import os
import sys
from threading import Event
from uuid import UUID
from urllib.parse import urlsplit

import pychromecast

# Default Media Receiver (plays audio and video).
APP_ID = "CC1AD845"

connections = {}


def known_hosts():
    return os.environ.get("HITORI_CAST_HOSTS", "").replace(",", " ").split()


def connect(receiver_id, hosts):
    if receiver_id in connections:
        receiver, browser = connections[receiver_id]
        if receiver.socket_client.is_connected:
            return receiver
        connections.pop(receiver_id)
        receiver.disconnect(timeout=2)
        browser.stop_discovery()
    devices, browser = pychromecast.get_listed_chromecasts(
        uuids=[UUID(receiver_id)], known_hosts=hosts, discovery_timeout=5, tries=1, timeout=5,
    )
    try:
        if not devices:
            raise RuntimeError("Chromecast is no longer reachable")
        receiver = devices[0]
        receiver.wait(timeout=8)
    except Exception:
        if devices:
            devices[0].disconnect(timeout=2)
        browser.stop_discovery()
        raise
    connections[receiver_id] = (receiver, browser)
    return receiver


def refresh_status(media):
    updated = Event()
    media.update_status(callback_function=lambda *_: updated.set())
    if not updated.wait(2):
        raise RuntimeError("Chromecast did not report playback status")


def close_connection(receiver_id):
    """Close an active Default Media Receiver and socket for a cached connection.

    Returns False when the bridge has no live connection for this receiver, so
    repeat disconnect/unpair calls stay safe after a server or bridge restart.
    """
    entry = connections.pop(receiver_id, None)
    if entry is None:
        return False
    receiver, browser = entry
    try:
        if receiver.status.app_id == APP_ID:
            receiver.quit_app(timeout=5)
    finally:
        receiver.disconnect(timeout=2)
        browser.stop_discovery()
    return True


def path_of(url):
    return urlsplit(url or "").path


def _field(source, *names, default=None):
    """Read the first present attribute/key from a dict or pychromecast object."""
    if source is None:
        return default
    for name in names:
        value = source.get(name) if isinstance(source, dict) else getattr(source, name, None)
        if value not in (None, ""):
            return value
    return default


def _image_url(image):
    if isinstance(image, str):
        return image or None
    return _field(image, "url")


def _media_metadata(status):
    # Older PyChromecast exposes media_info.metadata; newer releases flatten
    # the same values into status.media_metadata with convenience properties.
    info = getattr(status, "media_info", None)
    metadata = _field(info, "metadata") or getattr(status, "media_metadata", None)
    return info, (metadata or {})


def status_payload(receiver, status, matching):
    info, metadata = _media_metadata(status)
    title = (
        _field(metadata, "title")
        or _field(info, "title")
        or getattr(status, "title", None)
        or ""
    )
    artist = (
        _field(metadata, "artist")
        or _field(info, "artist")
        or getattr(status, "artist", None)
        or ""
    )
    album = (
        _field(metadata, "albumName", "album_name")
        or _field(info, "album_name", "albumName")
        or getattr(status, "album_name", None)
        or ""
    )
    images = (
        _field(metadata, "images")
        or _field(info, "images")
        or getattr(status, "images", None)
        or []
    )
    image = next((url for url in (_image_url(item) for item in images) if url), None)
    position = getattr(status, "adjusted_current_time", None)
    if position is None:
        position = getattr(status, "current_time", None)
    duration = getattr(status, "duration", None)
    if duration is None:
        duration = _field(info, "duration")
    return {
        "matching": matching, "state": status.player_state,
        "content_id": status.content_id, "app_id": receiver.status.app_id,
        "finished": matching and status.idle_reason == "FINISHED",
        "idle_reason": status.idle_reason,
        "position": position, "current_time": position, "duration": duration,
        "title": title, "artist": artist, "album": album, "image": image,
        "volume": receiver.status.volume_level * 100,
        "muted": receiver.status.volume_muted,
    }


def discover(hosts):
    # Audio, group and cast devices are all valid targets for a music player.
    devices, browser = pychromecast.discovery.discover_chromecasts(timeout=4, known_hosts=hosts)
    try:
        return {"receivers": [
            {
                "id": str(device.uuid),
                "name": device.friendly_name,
                "type": device.cast_type,
                "model": device.model_name,
                "host": device.host,
            }
            for device in devices
        ]}
    finally:
        browser.stop_discovery()


def play(receiver, request):
    if receiver.status.app_id != APP_ID:
        receiver.start_app(APP_ID, timeout=8)
    acknowledged = Event()
    result = []

    def loaded(success, response):
        result.append(bool(success and response is not None and response.get("type") == "MEDIA_STATUS"))
        acknowledged.set()

    metadata = {
        "metadataType": 3,  # MusicTrackMediaMetadata
        "title": request.get("title") or "",
        "artist": request.get("artist") or "",
        "albumName": request.get("album") or "",
    }
    if request.get("thumb"):
        metadata["images"] = [{"url": request["thumb"]}]
    duration = request.get("duration")
    receiver.media_controller.play_media(
        request["url"],
        request.get("content_type") or "audio/mpeg",
        title=request.get("title"),
        thumb=request.get("thumb"),
        current_time=request.get("position") or 0,
        autoplay=not request.get("paused", False),
        stream_type="BUFFERED",
        metadata=metadata,
        media_info={"duration": duration} if duration else None,
        callback_function=loaded,
    )
    if not acknowledged.wait(10) or not result[0]:
        status = receiver.media_controller.status
        matching = path_of(status.content_id) == path_of(request["url"])
        if not matching or status.player_state not in ("BUFFERING", "PLAYING", "PAUSED"):
            raise RuntimeError("The Chromecast rejected the stream or did not acknowledge it")
    return {"accepted": True}


def control(receiver, request):
    command = request["command"]
    media = receiver.media_controller
    media_path = request.get("media_path")
    if command == "status" or (media_path and path_of(media.status.content_id) != media_path):
        refresh_status(media)
    status = media.status
    matching = (not media_path) or path_of(status.content_id) == media_path
    if command == "status":
        return status_payload(receiver, status, matching)
    if command == "volume":
        receiver.set_volume(float(request["value"]) / 100, timeout=5)
        return {"accepted": True}
    if not matching or status.player_state == "IDLE":
        raise RuntimeError("This Chromecast session has ended")
    if command == "seek":
        if status.media_session_id is None:
            raise RuntimeError("This Chromecast session has ended")
        received = Event()
        responses = []

        def sought(success, response):
            responses.append(bool(success and response and response.get("type") == "MEDIA_STATUS"))
            received.set()

        media.send_message({
            "type": "SEEK", "mediaSessionId": status.media_session_id,
            "currentTime": request["value"],
            "resumeState": "PLAYBACK_PAUSE" if status.player_is_paused else "PLAYBACK_START",
        }, inc_session_id=True, callback_function=sought)
        if not received.wait(5) or not responses[0]:
            raise RuntimeError("Chromecast did not accept the seek")
        return {"accepted": True}
    commands = {"pause": media.pause, "play": media.play, "stop": media.stop}
    if command not in commands:
        raise RuntimeError("Unknown command: " + str(command))
    commands[command](timeout=5)
    return {"accepted": True}


def main(request):
    hosts = known_hosts()
    command = request.get("command")
    if command == "discover" or not request.get("receiver"):
        return discover(hosts)
    if command == "disconnect":
        # Idempotent: never reconnect just to close a session that is already gone.
        closed = close_connection(request["receiver"])
        return {"disconnected": True, "was_connected": closed}
    receiver = connect(request["receiver"], hosts)
    if command == "pair":
        if receiver.status.app_id != APP_ID:
            receiver.start_app(APP_ID, timeout=8)
        return {"ready": True, "name": receiver.cast_info.friendly_name}
    if command == "unpair":
        close_connection(request["receiver"])
        return {"disconnected": True}
    if command == "play":
        return play(receiver, request)
    return control(receiver, request)


if __name__ == "__main__":
    # Line-delimited JSON protocol: one request per line on stdin, one response per line on stdout.
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            response = main(json.loads(line))
        except Exception as error:
            response = {"error": str(error) or type(error).__name__}
        print(json.dumps(response), flush=True)
