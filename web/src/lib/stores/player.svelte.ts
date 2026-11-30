// Browser playback engine: HTML5 audio, queue/shuffle/repeat, synced LRC,
// scrobbling, Media Session, keyboard shortcuts, and Cast/Companion routing.

import { browser } from '$app/environment';
import { api, type CastStatus, type Lyrics, type Track } from './api';
import { settingsStore } from './settings.svelte';
import { toast } from './toast.svelte';
import { streamUrlFor } from '../format';
import { buildLyricsVariants, stripLrcTimestamps, type LyricsVariant } from '../lyrics';

export type RepeatMode = 'off' | 'all' | 'one';
export type RemoteTarget = { kind: 'cast' | 'device'; id: string; name: string };
export type SheetTab = 'lyrics' | 'queue';

export interface LrcLine {
	time: number;
	text: string;
}

/** Parse LRC timestamps such as [01:23.45] (multiple tags per line allowed). */
export function parseLrc(source: string | null | undefined): LrcLine[] {
	if (!source) return [];
	const lines: LrcLine[] = [];
	for (const raw of source.split(/\r?\n/)) {
		const stamps = [...raw.matchAll(/\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g)];
		if (!stamps.length) continue;
		const text = raw.replace(/\[[^\]]*\]/g, '').trim();
		if (!text) continue;
		for (const match of stamps) {
			const minutes = Number(match[1]);
			const seconds = Number(match[2]);
			const fractionRaw = match[3] ?? '';
			const fraction = fractionRaw
				? Number(fractionRaw) / (fractionRaw.length === 1 ? 10 : fractionRaw.length === 2 ? 100 : 1000)
				: 0;
			lines.push({ time: minutes * 60 + seconds + fraction, text });
		}
	}
	return lines.sort((a, b) => a.time - b.time);
}

function shuffled<T>(items: T[]): T[] {
	const copy = [...items];
	for (let i = copy.length - 1; i > 0; i--) {
		const j = Math.floor(Math.random() * (i + 1));
		[copy[i], copy[j]] = [copy[j], copy[i]];
	}
	return copy;
}

function messageOf(error: unknown, fallback: string): string {
	return error instanceof Error ? error.message : fallback;
}

const LAST_TRACK_KEY = 'hitori-last-track';
const VOLUME_KEY = 'hitori-volume';

class PlayerStore {
	current = $state<Track | null>(null);
	queue = $state<Track[]>([]);
	index = $state(-1);
	playing = $state(false);
	time = $state(0);
	duration = $state(0);
	volume = $state(0.85);
	muted = $state(false);
	shuffle = $state(false);
	repeat = $state<RepeatMode>('off');
	expanded = $state(false);
	sheetTab = $state<SheetTab>('lyrics');
	lyrics = $state<Lyrics | null>(null);
	lyricsLoading = $state(false);
	lyricsVariantId = $state<string | null>(null);
	generatedRomaji = $state<string | null>(null);
	romajiLoading = $state(false);
	remote = $state<RemoteTarget | null>(null);
	castStatus = $state<CastStatus | null>(null);
	castNowPlaying = $state<{
		title: string;
		artist: string;
		album: string;
		image: string | null;
	} | null>(null);
	error = $state('');
	lastTrack = $state<Track | null>(null);
	autoAdvance = $state(true);

	lyricsVariants = $derived(buildLyricsVariants(this.lyrics));
	activeLyricsVariant = $derived.by((): LyricsVariant | null => {
		const variants = this.lyricsVariants;
		const found =
			(this.lyricsVariantId ? variants.find((variant) => variant.id === this.lyricsVariantId) : null) ??
			variants[0] ??
			null;
		if (!found) return null;
		if (found.kind === 'romaji') return { ...found, synced: this.generatedRomaji ?? undefined };
		return found;
	});
	lyricsLines = $derived(parseLrc(this.activeLyricsVariant?.synced));
	lyricsPlain = $derived(
		this.activeLyricsVariant?.kind === 'plain'
			? this.activeLyricsVariant.plain
			: this.activeLyricsVariant?.kind === 'romaji' && !this.lyricsLines.length
				? this.generatedRomaji
				: null
	);

	#audio: HTMLAudioElement | null = null;
	#session = { trackId: 0, secs: 0, scrobbled: false, lastTime: 0 };
	#pollId: ReturnType<typeof setInterval> | null = null;
	#castEpoch = 0;
	#castFinishedFor = 0;
	#lyricsRequest = 0;
	#romajiRequest = 0;
	#romajiTrackId: number | null = null;
	#seekTimer: ReturnType<typeof setTimeout> | null = null;
	#volumeTimer: ReturnType<typeof setTimeout> | null = null;
	#beforePlayListeners = new Set<() => void>();
	#externalTransport: {
		isActive: () => boolean;
		toggle: () => void;
		toggleMute: () => void;
	} | null = null;

	/** Subscribe to local/remote playback start so mutually exclusive engines (like live radio) can stop. */
	onBeforePlay(listener: () => void): () => void {
		this.#beforePlayListeners.add(listener);
		return () => {
			this.#beforePlayListeners.delete(listener);
		};
	}

	/** Register an external active transport (such as live radio) to handle keyboard play/mute shortcuts. */
	setExternalTransport(
		transport: {
			isActive: () => boolean;
			toggle: () => void;
			toggleMute: () => void;
		} | null
	) {
		this.#externalTransport = transport;
	}

	#notifyBeforePlay() {
		for (const listener of this.#beforePlayListeners) {
			listener();
		}
	}

	get hasTrack() {
		return this.current !== null;
	}

	get upcomingCount() {
		return Math.max(0, this.queue.length - this.index - 1);
	}

	get progress() {
		if (!this.duration) return 0;
		return Math.min(100, Math.max(0, (this.time / this.duration) * 100));
	}

	get lastPlayedOrCurrent() {
		return this.current ?? this.lastTrack;
	}

	boot() {
		if (!browser) return;
		try {
			const rawVolume = localStorage.getItem(VOLUME_KEY);
			if (rawVolume !== null) this.volume = Math.min(1, Math.max(0, Number(rawVolume) || 0));
		} catch {
			/* ignore */
		}
		try {
			const raw = localStorage.getItem(LAST_TRACK_KEY);
			if (raw) this.lastTrack = JSON.parse(raw) as Track;
		} catch {
			/* ignore a corrupt cache */
		}
	}

	ensureAudio(): HTMLAudioElement {
		if (this.#audio) return this.#audio;
		const audio = new Audio();
		audio.preload = 'metadata';
		audio.volume = this.volume;
		audio.muted = this.muted;

		audio.addEventListener('timeupdate', () => {
			const now = audio.currentTime || 0;
			const delta = now - this.#session.lastTime;
			if (!audio.paused && delta > 0 && delta < 2) this.#session.secs += delta;
			this.#session.lastTime = now;
			this.time = now;
			if (audio.duration && Number.isFinite(audio.duration)) this.duration = audio.duration;
			this.maybeScrobble(false);
		});
		audio.addEventListener('loadedmetadata', () => {
			if (audio.duration && Number.isFinite(audio.duration)) this.duration = audio.duration;
			this.#session.lastTime = audio.currentTime || 0;
		});
		audio.addEventListener('play', () => {
			this.playing = true;
			this.#session.lastTime = audio.currentTime || 0;
		});
		audio.addEventListener('pause', () => {
			if (this.remote) return;
			this.playing = false;
		});
		audio.addEventListener('ended', () => this.onEnded());
		audio.addEventListener('error', () => {
			if (!this.current || this.remote) return;
			this.playing = false;
			this.error = 'This file could not be played. It may have moved or be unsupported.';
		});

		this.#audio = audio;
		return audio;
	}

	async playTracks(tracks: Track[], startIndex = 0) {
		if (!tracks.length) return;
		let list = [...tracks];
		let start = Math.min(Math.max(0, startIndex), list.length - 1);
		if (this.shuffle && list.length > 1) {
			const chosen = list[start];
			list = [chosen, ...shuffled(list.filter((_, i) => i !== start))];
			start = 0;
		}
		this.queue = list;
		await this.playAt(start);
	}

	/** Play a list in random order (Shuffle All / Shuffle Album). */
	async playShuffled(tracks: Track[]) {
		if (!tracks.length) return;
		this.queue = shuffled(tracks);
		await this.playAt(0);
	}

	async playTrack(track: Track) {
		await this.playTracks([track], 0);
	}

	async playAt(index: number) {
		if (index < 0 || index >= this.queue.length) return;
		this.index = index;
		this.current = this.queue[index];
		this.rememberLast(this.current);
		await this.startCurrent();
	}

	async startCurrent(fromTime = 0, autoplay = true) {
		const track = this.current;
		if (!track) return;
		if (autoplay) this.#notifyBeforePlay();
		this.error = '';
		if (fromTime === 0) this.time = 0;
		this.duration = track.durationSecs || 0;
		this.#castFinishedFor = 0;
		this.resetSession(track.id);
		void this.loadLyrics(track.id);
		this.setMediaSession(track);

		if (this.remote) {
			this.#audio?.pause();
			this.playing = autoplay;
			try {
				if (this.remote.kind === 'cast') {
					await api.castPlay({
						receiver: this.remote.id,
						trackId: track.id,
						position: fromTime,
						paused: !autoplay
					});
					this.startCastPolling();
				} else {
					await api.deviceCommand(this.remote.id, { type: 'load', trackId: track.id });
					if (autoplay) await api.deviceCommand(this.remote.id, { type: 'play' });
				}
				return;
			} catch (error) {
				toast.error(messageOf(error, 'Remote playback failed; switched back to this browser'));
				this.stopCastPolling();
				this.remote = null;
			}
		}
		await this.startLocal(fromTime, autoplay);
	}

	async startLocal(at = 0, shouldPlay = true) {
		const track = this.current;
		if (!track) return;
		const audio = this.ensureAudio();
		this.#session.lastTime = at;
		audio.src = streamUrlFor(track);
		try {
			audio.currentTime = 0;
		} catch {
			/* metadata not ready yet */
		}
		if (at > 0) {
			audio.addEventListener(
				'loadedmetadata',
				() => {
					try {
						audio.currentTime = at;
					} catch {
						/* ignore */
					}
				},
				{ once: true }
			);
		}
		this.time = at;
		if (!shouldPlay) {
			audio.load();
			this.playing = false;
			return;
		}
		try {
			await audio.play();
			this.playing = true;
		} catch (error) {
			this.playing = false;
			this.error = 'Playback was blocked by the browser. Press play to start.';
			console.warn('playback blocked', error);
		}
	}

	async toggle() {
		if (!this.current) {
			await this.resume();
			return;
		}
		if (this.remote) {
			const command = this.playing ? 'pause' : 'play';
			if (command === 'play') this.#notifyBeforePlay();
			this.playing = !this.playing;
			try {
				if (this.remote.kind === 'cast') {
					await api.castCommand({ receiver: this.remote.id, command });
				} else {
					await api.deviceCommand(this.remote.id, { type: command });
				}
			} catch (error) {
				this.playing = !this.playing;
				toast.error(messageOf(error, 'Could not reach the remote device'));
			}
			return;
		}
		const audio = this.ensureAudio();
		if (!audio.src) {
			await this.startLocal(this.time, true);
			return;
		}
		if (audio.paused) {
			this.#notifyBeforePlay();
			try {
				await audio.play();
			} catch (error) {
				toast.error(messageOf(error, 'Playback was blocked'));
			}
		} else {
			audio.pause();
		}
	}

	async play() {
		if (this.playing) return;
		await this.toggle();
	}

	pause() {
		if (!this.playing) return;
		if (this.remote) {
			void this.toggle();
			return;
		}
		this.#audio?.pause();
		this.playing = false;
	}

	stop() {
		this.#audio?.pause();
		this.#audio?.removeAttribute('src');
		this.#audio?.load();
		if (this.remote) {
			if (this.remote.kind === 'cast') {
				void api.castCommand({ receiver: this.remote.id, command: 'stop' }).catch(() => {});
			} else {
				void api.deviceCommand(this.remote.id, { type: 'stop' }).catch(() => {});
			}
		}
		this.playing = false;
		this.time = 0;
		this.duration = 0;
		this.#session = { trackId: 0, secs: 0, scrobbled: false, lastTime: 0 };
	}

	/** Stop playback, tear down the active queue, and close the now-playing sheet. */
	quit() {
		const castId = this.remote?.kind === 'cast' ? this.remote.id : null;
		if (castId) {
			// Detach before stop() so Cast receives only "disconnect", not stop+disconnect.
			// The saved pairing is intentionally left intact.
			this.stopCastPolling();
			this.remote = null;
		}
		this.stop();
		if (castId) {
			void api
				.castCommand({ receiver: castId, command: 'disconnect' })
				.then((result) => {
					if (result.warning) toast.push(result.warning);
				})
				.catch(() => {});
		}
		this.current = null;
		this.queue = [];
		this.index = -1;
		this.expanded = false;
		this.lyrics = null;
		this.generatedRomaji = null;
		this.error = '';
		if (browser && 'mediaSession' in navigator) {
			try {
				navigator.mediaSession.metadata = null;
				navigator.mediaSession.playbackState = 'none';
			} catch {
				/* ignore */
			}
		}
	}

	async resume() {
		const target = this.current ?? this.lastTrack;
		if (target) {
			try {
				await this.playTrack(target);
				return;
			} catch {
				/* fall through to a random library track */
			}
		}
		await this.playRandom();
	}

	async playRandom() {
		try {
			const result = await api.tracks({ sort: 'random', limit: 500 });
			if (result.tracks.length) await this.playTracks(result.tracks, 0);
			else toast.push('Your library is empty — scan it from Settings first');
		} catch (error) {
			toast.error(messageOf(error, 'Could not load tracks'));
		}
	}

	async next(manual = true) {
		if (!this.queue.length) return;
		if (this.index < this.queue.length - 1) {
			await this.playAt(this.index + 1);
			return;
		}
		if (this.repeat === 'all') {
			await this.playAt(0);
			return;
		}
		if (manual) {
			this.pause();
			this.seek(0);
		}
	}

	async previous() {
		if (!this.queue.length) return;
		if (this.time > 4) {
			this.seek(0);
			return;
		}
		if (this.index > 0) {
			await this.playAt(this.index - 1);
			return;
		}
		this.seek(0);
	}

	seek(seconds: number) {
		if (!this.current) return;
		const max = this.duration || this.current.durationSecs || 0;
		const target = Math.min(Math.max(0, seconds), max || seconds);
		this.time = target;
		this.#session.lastTime = target;
		if (this.#audio && !this.remote) {
			try {
				this.#audio.currentTime = target;
			} catch {
				/* ignore */
			}
		}
		if (this.remote) {
			if (this.#seekTimer) clearTimeout(this.#seekTimer);
			this.#seekTimer = setTimeout(() => {
				if (!this.remote) return;
				if (this.remote.kind === 'cast') {
					void api.castCommand({ receiver: this.remote.id, command: 'seek', value: target }).catch(() => {});
				} else {
					void api
						.deviceCommand(this.remote.id, { type: 'seek', position: target })
						.catch(() => {});
				}
			}, 180);
		}
	}

	setVolume(value: number) {
		this.volume = Math.min(1, Math.max(0, value));
		this.muted = false;
		if (this.#audio) {
			this.#audio.volume = this.volume;
			this.#audio.muted = false;
		}
		try {
			localStorage.setItem(VOLUME_KEY, String(this.volume));
		} catch {
			/* ignore */
		}
		if (this.remote) {
			if (this.#volumeTimer) clearTimeout(this.#volumeTimer);
			this.#volumeTimer = setTimeout(() => {
				if (!this.remote) return;
				if (this.remote.kind === 'cast') {
					void api
						.castCommand({ receiver: this.remote.id, command: 'volume', value: Math.round(this.volume * 100) })
						.catch(() => {});
				} else {
					void api
						.deviceCommand(this.remote.id, { type: 'volume', value: Math.round(this.volume * 100) })
						.catch(() => {});
				}
			}, 180);
		}
	}

	toggleMute() {
		this.muted = !this.muted;
		if (this.#audio) this.#audio.muted = this.muted;
		if (this.remote) {
			const value = this.muted ? 0 : this.volume;
			if (this.remote.kind === 'cast') {
				void api
					.castCommand({ receiver: this.remote.id, command: 'volume', value: Math.round(value * 100) })
					.catch(() => {});
			} else {
				void api
					.deviceCommand(this.remote.id, { type: 'volume', value: Math.round(value * 100) })
					.catch(() => {});
			}
		}
	}

	toggleShuffle() {
		this.shuffle = !this.shuffle;
		if (!this.shuffle) {
			toast.push('Shuffle off');
			return;
		}
		if (this.queue.length > 1) {
			// Use the queue index (not the track id) so duplicate tracks stay safe.
			const hasCurrent = this.index >= 0 && this.index < this.queue.length;
			const current = hasCurrent ? this.queue[this.index] : null;
			const rest = hasCurrent ? this.queue.filter((_, i) => i !== this.index) : this.queue;
			this.queue = current ? [current, ...shuffled(rest)] : shuffled(this.queue);
			this.index = current ? 0 : -1;
		}
		toast.push('Shuffle on');
	}

	/** Shuffle the upcoming queue while keeping the active track first. */
	shuffleQueue() {
		if (this.queue.length < 2) return;
		const hasCurrent = this.index >= 0 && this.index < this.queue.length;
		const current = hasCurrent ? this.queue[this.index] : null;
		const rest = hasCurrent ? this.queue.filter((_, i) => i !== this.index) : this.queue;
		if (current) {
			this.queue = [current, ...shuffled(rest)];
			this.index = 0;
		} else {
			this.queue = shuffled(this.queue);
			this.index = -1;
		}
		this.shuffle = true;
		toast.success('Queue shuffled');
	}

	toggleRepeat() {
		this.repeat = this.repeat === 'off' ? 'all' : this.repeat === 'all' ? 'one' : 'off';
		toast.push(
			this.repeat === 'off' ? 'Repeat off' : this.repeat === 'all' ? 'Repeat all' : 'Repeat one'
		);
	}

	addNext(track: Track) {
		const at = this.current ? this.index + 1 : this.queue.length;
		this.queue = [...this.queue.slice(0, at), track, ...this.queue.slice(at)];
		toast.success(`Playing next: ${track.title}`);
	}

	addToQueue(tracks: Track[] | Track) {
		const list = Array.isArray(tracks) ? tracks : [tracks];
		if (!list.length) return;
		this.queue = [...this.queue, ...list];
		toast.success(list.length === 1 ? `Added ${list[0].title} to the queue` : `Added ${list.length} tracks to the queue`);
	}

	playQueueItem(index: number) {
		void this.playAt(index);
	}

	removeFromQueue(index: number) {
		if (index < 0 || index >= this.queue.length) return;
		const removingCurrent = index === this.index;
		this.queue = this.queue.filter((_, i) => i !== index);
		if (removingCurrent) {
			this.stop();
			this.current = null;
			this.index = -1;
		} else if (index < this.index) {
			this.index -= 1;
		}
	}

	/**
	 * Drop deleted tracks from the queue. If the active track was deleted,
	 * playback stops and `current` is cleared rather than advancing into a
	 * file that no longer exists; the rest of the queue stays intact.
	 */
	removeTracksByIds(ids: number[]) {
		if (!ids.length) return;
		const removed = new Set(ids);
		const activeId = this.current?.id ?? null;
		const removedActive = activeId !== null && removed.has(activeId);
		const nextQueue = this.queue.filter((track) => !removed.has(track.id));

		this.queue = nextQueue;
		if (removedActive) {
			this.stop();
			this.current = null;
			this.index = -1;
			if (browser && 'mediaSession' in navigator) {
				try {
					navigator.mediaSession.metadata = null;
				} catch {
					/* ignore */
				}
			}
		} else {
			this.index =
				activeId !== null ? nextQueue.findIndex((track) => track.id === activeId) : -1;
		}

		if (this.lastTrack && removed.has(this.lastTrack.id)) {
			this.lastTrack = null;
			if (browser) {
				try {
					localStorage.removeItem(LAST_TRACK_KEY);
				} catch {
					/* ignore */
				}
			}
		}
	}

	moveQueue(from: number, to: number) {
		if (from === to || from < 0 || from >= this.queue.length) return;
		const target = Math.min(Math.max(0, to), this.queue.length - 1);
		const currentId = this.current?.id;
		const next = [...this.queue];
		const [moved] = next.splice(from, 1);
		next.splice(target, 0, moved);
		this.queue = next;
		this.index = currentId !== undefined ? next.findIndex((t) => t.id === currentId) : -1;
	}

	clearUpNext() {
		if (this.index < 0) {
			this.queue = [];
			return;
		}
		this.queue = this.queue.slice(0, this.index + 1);
	}

	async setRemote(target: RemoteTarget | null) {
		if ((target?.kind ?? null) === (this.remote?.kind ?? null) && (target?.id ?? '') === (this.remote?.id ?? '')) {
			return;
		}
		const wasPlaying = this.playing;
		const resumeAt = this.time;
		this.stopCastPolling();
		this.remote = target;
		if (target) {
			if (target.kind === 'cast') this.startCastPolling();
			toast.success(`Output: ${target.name}`);
			if (this.current) await this.startCurrent(resumeAt, wasPlaying);
		} else {
			toast.push('Playing in this browser');
			if (this.current) await this.startLocal(resumeAt, wasPlaying);
		}
	}

	/**
	 * Explicitly close the active Chromecast session and fall back to this browser.
	 * Stops Cast polling first so no in-flight status update repopulates the old
	 * target; the saved pairing is left intact. On a failed or ambiguous response
	 * the remote is retained and polling restarts so the user can retry.
	 */
	async disconnectCast() {
		const target = this.remote;
		if (!target || target.kind !== 'cast') return;
		const wasPlaying = this.playing;
		const resumeAt = this.time;
		this.stopCastPolling();

		let confirmed = false;
		try {
			const result = await api.castCommand({ receiver: target.id, command: 'disconnect' });
			if (result.wasConnected === false) {
				// No active connection exists, so the session is already gone.
				confirmed = true;
				toast.push(result.warning || 'Chromecast was not connected');
			} else if (result.disconnected === true && !result.warning) {
				confirmed = true;
				toast.success('Disconnected from Chromecast');
			} else {
				// Bridge busy/timeout or unknown shape: the TV may still be playing.
				toast.error(result.warning || 'Could not confirm the Chromecast disconnected');
			}
		} catch (error) {
			toast.error(messageOf(error, 'Could not disconnect from Chromecast'));
		}

		if (confirmed) {
			if (this.remote?.kind === 'cast' && this.remote.id === target.id) this.remote = null;
			if (!this.remote && this.current) await this.startLocal(resumeAt, wasPlaying);
			return;
		}
		// Keep the cast card and remote, and resume live status for a retry.
		if (this.remote?.kind === 'cast' && this.remote.id === target.id) this.startCastPolling();
	}

	startCastPolling() {
		this.stopCastPolling();
		const epoch = this.#castEpoch;
		this.#pollId = setInterval(() => {
			const remote = this.remote;
			if (!remote || remote.kind !== 'cast') {
				this.stopCastPolling();
				return;
			}
			void api
				.castStatus(remote.id)
				.then((status) => {
					// Drop responses for a target we already left (disconnect/switch).
					if (epoch !== this.#castEpoch) return;
					this.castStatus = status;
					const raw = status as Record<string, unknown>;
					const text = (value: unknown) => (typeof value === 'string' ? value.trim() : '');
					const castTitle = text(raw.title);
					const castArtist = text(raw.artist);
					const castAlbum = text(raw.album);
					const castImage = text(raw.image);
					this.castNowPlaying =
						castTitle || castArtist || castAlbum || castImage
							? {
									title: castTitle || this.current?.title || '',
									artist: castArtist || this.current?.artist || '',
									album: castAlbum || this.current?.album || '',
									image: castImage || this.current?.artworkUrl || null
								}
							: null;
					const position = Number(raw.position ?? raw.current_time ?? raw.currentTime);
					if (Number.isFinite(position) && position >= 0) this.time = position;
					const duration = Number(raw.duration);
					if (Number.isFinite(duration) && duration > 0) this.duration = duration;
					const castVolume = Number(raw.volume);
					if (Number.isFinite(castVolume) && castVolume >= 0 && castVolume <= 100) {
						this.volume = castVolume / 100;
						if (this.#audio) this.#audio.volume = this.volume;
					}
					if (typeof raw.muted === 'boolean') {
						this.muted = raw.muted;
						if (this.#audio) this.#audio.muted = this.muted;
					}
					const state = String(raw.state ?? raw.player_state ?? raw.playerState ?? '');
					if (state === 'PLAYING') this.playing = true;
					else if (state === 'PAUSED' || state === 'IDLE') this.playing = false;
					const delta = position - this.#session.lastTime;
					if (this.playing && Number.isFinite(position) && delta > 0 && delta < 8) {
						this.#session.secs += delta;
					}
					if (Number.isFinite(position)) this.#session.lastTime = position;
					this.maybeScrobble(false);
					if (
						raw.finished === true &&
						this.current &&
						status.trackId === this.current.id &&
						this.#castFinishedFor !== this.current.id
					) {
						this.#castFinishedFor = this.current.id;
						this.playing = false;
						this.onEnded();
					}
				})
				.catch(() => {
					/* keep the last known state; the bridge may be busy */
				});
		}, 3000);
	}

	stopCastPolling() {
		this.#castEpoch += 1;
		if (this.#pollId) {
			clearInterval(this.#pollId);
			this.#pollId = null;
		}
		this.castStatus = null;
		this.castNowPlaying = null;
	}

	async loadLyrics(trackId: number) {
		const token = ++this.#lyricsRequest;
		this.lyricsLoading = true;
		this.lyrics = null;
		this.lyricsVariantId = null;
		this.generatedRomaji = null;
		this.romajiLoading = false;
		this.#romajiRequest += 1;
		this.#romajiTrackId = null;
		try {
			const lyrics = await api.lyrics(trackId);
			if (token === this.#lyricsRequest) this.lyrics = lyrics;
		} catch {
			if (token === this.#lyricsRequest) this.lyrics = null;
		} finally {
			if (token === this.#lyricsRequest) this.lyricsLoading = false;
		}
	}

	async selectLyricsVariant(id: string) {
		const variant = this.lyricsVariants.find((entry) => entry.id === id);
		if (!variant) return;
		if (variant.kind !== 'romaji') {
			this.lyricsVariantId = variant.id;
			return;
		}

		const trackId = this.current?.id ?? 0;
		this.lyricsVariantId = variant.id;
		if (this.generatedRomaji && this.#romajiTrackId === trackId) return;

		const source = this.lyricsVariants.find((entry) => entry.id === variant.sourceVariantId);
		if (!source) {
			this.lyricsVariantId = null;
			return;
		}

		const requestToken = ++this.#romajiRequest;
		const lyricsToken = this.#lyricsRequest;
		const stillCurrent = () =>
			requestToken === this.#romajiRequest && lyricsToken === this.#lyricsRequest;
		this.romajiLoading = true;
		try {
			let generated: string | null = null;
			if (source.synced) {
				const lines = stripLrcTimestamps(source.synced).filter((line) => line.prefix && line.body);
				const body = lines.map((line) => line.body).join('\n');
				const result = await api.romaji(body);
				if (!stillCurrent()) return;
				const translated = result.text.split(/\r?\n/);
				generated = lines
					.map((line, index) => {
						const text = (translated[index] ?? '').trim();
						return `${line.prefix} ${text || line.body}`;
					})
					.join('\n');
			} else if (source.plain) {
				const result = await api.romaji(source.plain);
				if (!stillCurrent()) return;
				generated = result.text;
			}
			if (!stillCurrent()) return;
			this.generatedRomaji = generated;
			this.#romajiTrackId = trackId;
		} catch (error) {
			if (!stillCurrent()) return;
			toast.error(messageOf(error, 'Could not generate Romaji'));
			if (this.lyricsVariantId === variant.id) this.lyricsVariantId = source.id;
			this.generatedRomaji = null;
			this.#romajiTrackId = null;
		} finally {
			if (requestToken === this.#romajiRequest) this.romajiLoading = false;
		}
	}

	async refreshLyrics() {
		const track = this.current;
		if (!track) return;
		try {
			const result = await api.refreshLyrics(track.id);
			if (result.found) {
				await this.loadLyrics(track.id);
				toast.success('Lyrics refreshed');
			} else {
				toast.push('No lyrics found for this track');
			}
		} catch (error) {
			toast.error(messageOf(error, 'Could not refresh lyrics'));
		}
	}

	async saveLyrics(text: string) {
		const track = this.current;
		if (!track) return false;
		try {
			this.lyrics = await api.setLyrics(track.id, text);
			toast.success('Lyrics saved');
			return true;
		} catch (error) {
			toast.error(messageOf(error, 'Could not save lyrics'));
			return false;
		}
	}

	setMediaSession(track: Track) {
		if (!browser || !('mediaSession' in navigator)) return;
		try {
			const artwork = track.artworkUrl
				? [
						{
							src: new URL(track.artworkUrl, location.href).href,
							sizes: '512x512',
							type: 'image/jpeg'
						}
					]
				: [];
			navigator.mediaSession.metadata = new MediaMetadata({
				title: track.title,
				artist: track.artist,
				album: track.album,
				artwork
			});
			navigator.mediaSession.setActionHandler('play', () => void this.toggle());
			navigator.mediaSession.setActionHandler('pause', () => void this.toggle());
			navigator.mediaSession.setActionHandler('previoustrack', () => void this.previous());
			navigator.mediaSession.setActionHandler('nexttrack', () => void this.next());
			navigator.mediaSession.setActionHandler('seekto', (details) => {
				if (typeof details.seekTime === 'number') this.seek(details.seekTime);
			});
		} catch {
			/* Media Session is best-effort */
		}
	}

	attachKeyboard(): () => void {
		if (!browser) return () => {};
		const handler = (event: KeyboardEvent) => {
			if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
			if (document.querySelector('.modal-layer')) return;
			const target = event.target as HTMLElement | null;
			if (
				target &&
				(target.tagName === 'INPUT' ||
					target.tagName === 'TEXTAREA' ||
					target.tagName === 'SELECT' ||
					target.isContentEditable)
			) {
				return;
			}
			// Don't hijack Space when a button/link is focused; it activates that control.
			if (event.key === ' ' && target?.closest('button, a, [role="button"]')) {
				return;
			}
			const externalActive = this.#externalTransport?.isActive() ?? false;
			switch (event.key) {
				case ' ':
					event.preventDefault();
					if (externalActive) this.#externalTransport?.toggle();
					else void this.toggle();
					break;
				case 'ArrowLeft':
					if (externalActive) return;
					event.preventDefault();
					this.seek(this.time - 5);
					break;
				case 'ArrowRight':
					if (externalActive) return;
					event.preventDefault();
					this.seek(this.time + 5);
					break;
				case 'm':
				case 'M':
					event.preventDefault();
					if (externalActive) this.#externalTransport?.toggleMute();
					else this.toggleMute();
					break;
				case 'l':
				case 'L':
					event.preventDefault();
					this.expanded = !this.expanded;
					break;
				case '/':
					event.preventDefault();
					document.querySelector<HTMLInputElement>('[data-search-input]')?.focus();
					break;
			}
		};
		window.addEventListener('keydown', handler);
		return () => window.removeEventListener('keydown', handler);
	}

	onEnded() {
		this.maybeScrobble(true);
		if (this.repeat === 'one') {
			void this.startCurrent(0, true);
			return;
		}
		if (!this.autoAdvance) {
			this.playing = false;
			this.time = this.duration;
			return;
		}
		if (this.index < this.queue.length - 1) {
			void this.playAt(this.index + 1);
			return;
		}
		if (this.repeat === 'all') {
			void this.playAt(0);
			return;
		}
		this.playing = false;
		this.time = this.duration;
	}

	resetSession(trackId: number) {
		this.#session = { trackId, secs: 0, scrobbled: false, lastTime: 0 };
	}

	maybeScrobble(completed: boolean) {
		const session = this.#session;
		if (!session.trackId || session.scrobbled) return;
		const threshold = Math.max(5, settingsStore.value.scrobbleThresholdSecs || 30);
		if (!completed && session.secs < threshold) return;
		session.scrobbled = true;
		void api
			.postPlay({
				trackId: session.trackId,
				source: 'web',
				listenedSecs: Math.round(session.secs),
				completed,
				tzOffsetMinutes: new Date().getTimezoneOffset()
			})
			.catch(() => {
				/* don't retry repeatedly; stats are best-effort */
			});
	}

	rememberLast(track: Track) {
		this.lastTrack = track;
		try {
			localStorage.setItem(LAST_TRACK_KEY, JSON.stringify(track));
		} catch {
			/* ignore */
		}
	}
}

export const player = new PlayerStore();
