// Internet radio engine: one shared HTMLAudioElement for every station, with
// hls.js loaded on demand for .m3u8 streams. Metadata is polled while on air.

import { browser } from '$app/environment';
import type Hls from 'hls.js';
import { api, type RadioAddBody, type RadioMetadata, type RadioStation } from './api';
import { player } from './player.svelte';

const VOLUME_KEY = 'hitori-radio-volume';
const LAST_STATION_KEY = 'hitori-radio-last-station';
const METADATA_INTERVAL_MS = 15_000;

function messageOf(error: unknown, fallback: string): string {
	return error instanceof Error && error.message ? error.message : fallback;
}

function storedVolume(): number {
	if (!browser) return 0.8;
	try {
		const raw = localStorage.getItem(VOLUME_KEY);
		if (raw === null) return 0.8;
		const value = Number(raw);
		return Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0.8;
	} catch {
		return 0.8;
	}
}

function sortStations(stations: RadioStation[]): RadioStation[] {
	return [...stations].sort(
		(a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }) || a.id - b.id
	);
}

function isHlsUrl(url: string): boolean {
	return /\.m3u8(?:[?#]|$)/i.test(url);
}

class RadioStore {
	stations = $state<RadioStation[]>([]);
	loading = $state(false);
	error = $state('');
	current = $state<RadioStation | null>(null);
	playing = $state(false);
	/** True once the user has started a station; drives the global Now Playing bar. */
	active = $state(false);
	volume = $state(storedVolume());
	metadata = $state<RadioMetadata | null>(null);
	metadataLoading = $state(false);
	playError = $state('');
	/** Album art discovered from the live track metadata, if a confident match was found. */
	discoveredArtwork = $state<string | null>(null);
	discoveredMeta = $state<{ title: string; artist: string; album: string; score: number } | null>(
		null
	);

	/** Best display line for the live stream, or an empty string. */
	get nowPlaying(): string {
		const meta = this.metadata;
		if (!meta) return '';
		const artist = meta.artist?.trim() ?? '';
		const title = meta.title?.trim() ?? '';
		if (artist && title) return `${artist} - ${title}`;
		return meta.streamTitle?.trim() || title || artist;
	}

	get hasMetadata(): boolean {
		return this.nowPlaying.length > 0;
	}

	/** Discovered track artwork with the station icon as the fallback. */
	get artworkUrl(): string | null {
		return this.discoveredArtwork ?? this.current?.logoUrl ?? null;
	}

	#audio: HTMLAudioElement | null = null;
	#hls: Hls | null = null;
	#metadataPollId: ReturnType<typeof setInterval> | null = null;
	#loadToken = 0;
	#metadataRequest = 0;
	#artworkRequest = 0;
	#discoveredKey: string | null = null;
	#mutedAt = 0.8;

	async load() {
		this.loading = true;
		this.error = '';
		try {
			const { stations } = await api.radioStations();
			this.stations = sortStations(stations);
			if (this.current) {
				const existing =
					this.stations.find((station) => station.id === this.current?.id) ?? null;
				if (!existing) {
					this.stop();
					this.#clearLastStation();
				}
				this.current = existing;
			} else {
				const lastId = this.#readLastStation();
				if (lastId !== null) {
					const existing = this.stations.find((station) => station.id === lastId) ?? null;
					if (!existing) this.#clearLastStation();
					this.current = existing;
				}
			}
		} catch (error) {
			this.error = messageOf(error, 'Could not load radio stations');
		} finally {
			this.loading = false;
		}
	}

	async play(station: RadioStation) {
		if (!browser) return;
		const audio = this.#ensureAudio();
		player.pause();
		this.playError = '';
		this.active = true;

		// Already loaded: just resume instead of tearing down the stream.
		if (this.current?.id === station.id && audio.src) {
			if (this.playing) return;
			try {
				await audio.play();
				this.playing = true;
				this.#startMetadataPolling(station.id);
			} catch (error) {
				this.playing = false;
				this.playError = messageOf(error, 'Playback was blocked. Press play to try again.');
			}
			return;
		}

		const token = ++this.#loadToken;
		this.#stopMetadataPolling();
		this.#metadataRequest += 1;
		this.metadata = null;
		this.metadataLoading = false;
		this.#clearDiscovered();
		this.current = station;
		this.playing = false;
		this.#persistLastStation(station.id);
		this.#teardownHls();
		audio.pause();
		audio.removeAttribute('src');
		audio.load();

		const begin = async () => {
			if (token !== this.#loadToken) return;
			try {
				await audio.play();
			} catch (error) {
				if (token !== this.#loadToken) return;
				this.playing = false;
				this.playError = messageOf(
					error,
					'This station could not be played. It may be offline or block browser playback.'
				);
				return;
			}
			if (token !== this.#loadToken) return;
			this.playing = true;
			this.#startMetadataPolling(station.id);
			this.#recordPlayed(station.id);
		};

		if (isHlsUrl(station.url)) {
			try {
				// The light build is enough for audio-only HLS and keeps the lazy chunk small.
				// @ts-ignore -- hls.js does not ship declarations for its light subpath.
				const module = (await import('hls.js/dist/hls.light.min.mjs')) as typeof import('hls.js');
				if (token !== this.#loadToken) return;
				const HlsPlayer = module.default;
				if (HlsPlayer.isSupported()) {
					const hls = new HlsPlayer({ enableWorker: true });
					this.#hls = hls;
					hls.on(HlsPlayer.Events.ERROR, (_event, data) => {
						if (token !== this.#loadToken || !data.fatal) return;
						this.playing = false;
						this.playError =
							'This HLS stream could not be played. The station may be offline or block browser playback.';
						this.#stopMetadataPolling();
						this.#teardownHls();
						audio.removeAttribute('src');
						audio.load();
					});
					const onManifestParsed = () => {
						hls.off(HlsPlayer.Events.MANIFEST_PARSED, onManifestParsed);
						void begin();
					};
					hls.on(HlsPlayer.Events.MANIFEST_PARSED, onManifestParsed);
					hls.loadSource(station.url);
					hls.attachMedia(audio);
				} else if (audio.canPlayType('application/vnd.apple.mpegurl')) {
					audio.src = station.url;
					await begin();
				} else {
					this.playError =
						'HLS playback is not supported in this browser. Try a direct MP3/AAC stream instead.';
				}
			} catch {
				if (token !== this.#loadToken) return;
				this.playError =
					'Could not load the HLS player (hls.js). Check your connection or use a direct MP3/AAC stream.';
			}
			return;
		}

		audio.src = station.url;
		await begin();
	}

	async toggle() {
		const station = this.current;
		if (!station) {
			const lastId = this.#readLastStation();
			const fallback =
				(lastId !== null ? this.stations.find((item) => item.id === lastId) : null) ??
				this.stations[0] ??
				null;
			if (fallback) await this.play(fallback);
			return;
		}

		const audio = this.#ensureAudio();
		if (!audio.src) {
			await this.play(station);
			return;
		}

		if (audio.paused) {
			player.pause();
			this.playError = '';
			this.active = true;
			try {
				await audio.play();
				this.playing = true;
				this.#startMetadataPolling(station.id);
			} catch (error) {
				this.playing = false;
				this.playError = messageOf(error, 'Playback was blocked. Press play to try again.');
			}
			return;
		}

		audio.pause();
		this.playing = false;
		this.#stopMetadataPolling();
	}

	pause() {
		this.#audio?.pause();
		this.playing = false;
		this.#stopMetadataPolling();
	}

	stop() {
		this.#loadToken += 1;
		this.#metadataRequest += 1;
		this.#stopMetadataPolling();
		this.#teardownHls();
		const audio = this.#audio;
		if (audio) {
			audio.pause();
			audio.removeAttribute('src');
			audio.load();
		}
		this.active = false;
		this.current = null;
		this.playing = false;
		this.metadata = null;
		this.metadataLoading = false;
		this.playError = '';
		this.#clearDiscovered();
	}

	toggleMute() {
		if (this.volume > 0) {
			this.#mutedAt = this.volume;
			this.setVolume(0);
		} else {
			this.setVolume(this.#mutedAt > 0 ? this.#mutedAt : 0.8);
		}
	}

	setVolume(value: number) {
		this.volume = Math.min(1, Math.max(0, value));
		if (this.#audio) this.#audio.volume = this.volume;
		if (!browser) return;
		try {
			localStorage.setItem(VOLUME_KEY, String(this.volume));
		} catch {
			/* storage may be unavailable in private mode */
		}
	}

	async refreshMetadata() {
		const station = this.current;
		if (!station) {
			this.metadata = null;
			this.#clearDiscovered();
			return;
		}
		if (this.metadataLoading) return;
		const token = ++this.#metadataRequest;
		const id = station.id;
		this.metadataLoading = true;
		try {
			const meta = await api.radioMetadata(id);
			if (token !== this.#metadataRequest || this.current?.id !== id) return;
			this.metadata = meta;
			this.#discoverArtwork(meta, id);
		} catch {
			/* live metadata is best-effort; keep the previous value */
		} finally {
			if (token === this.#metadataRequest) this.metadataLoading = false;
		}
	}

	async addStation(body: RadioAddBody) {
		const { station } = await api.addRadioStation(body);
		this.#mergeStation(station);
		return station;
	}

	async importPlaylist(url: string) {
		const result = await api.importRadioPlaylist(url);
		const byId = new Map(this.stations.map((station) => [station.id, station]));
		for (const station of result.stations) byId.set(station.id, station);
		this.stations = sortStations([...byId.values()]);
		return result;
	}

	async renameStation(id: number, name: string, genre: string, logoUrl?: string | null) {
		const body: { name: string; genre: string; logoUrl?: string | null } = {
			name: name.trim(),
			genre: genre.trim()
		};
		if (logoUrl !== undefined) body.logoUrl = logoUrl;
		const { station } = await api.updateRadioStation(id, body);
		this.#mergeStation(station);
		return station;
	}

	async removeStation(id: number) {
		const result = await api.deleteRadioStation(id);
		if (this.current?.id === id) {
			this.stop();
			this.current = null;
			this.#clearLastStation();
		}
		this.stations = this.stations.filter((station) => station.id !== id);
		return result;
	}

	#ensureAudio(): HTMLAudioElement {
		if (this.#audio) return this.#audio;
		const audio = new Audio();
		audio.preload = 'none';
		audio.volume = this.volume;

		audio.addEventListener('play', () => {
			this.playing = true;
		});
		audio.addEventListener('pause', () => {
			this.playing = false;
		});
		audio.addEventListener('ended', () => {
			this.playing = false;
			this.#stopMetadataPolling();
		});
		audio.addEventListener('error', () => {
			if (!this.current || !audio.currentSrc) return;
			this.playing = false;
			this.playError =
				this.playError ||
				'This station could not be played. It may be offline or use an unsupported stream format.';
			this.#stopMetadataPolling();
		});

		this.#audio = audio;
		return audio;
	}

	#teardownHls() {
		if (!this.#hls) return;
		try {
			this.#hls.destroy();
		} catch {
			/* the instance may already be torn down */
		}
		this.#hls = null;
	}

	#startMetadataPolling(id: number) {
		this.#stopMetadataPolling();
		void this.refreshMetadata();
		this.#metadataPollId = setInterval(() => {
			if (!this.playing || this.current?.id !== id) return;
			void this.refreshMetadata();
		}, METADATA_INTERVAL_MS);
	}

	#stopMetadataPolling() {
		if (this.#metadataPollId) {
			clearInterval(this.#metadataPollId);
			this.#metadataPollId = null;
		}
	}

	/**
	 * Best-effort artwork lookup for the current live song. Runs detached from the
	 * poll so playback and metadata display are never blocked; stale results are
	 * discarded via a request token plus a station/key check.
	 */
	#discoverArtwork(meta: RadioMetadata | null, stationId: number) {
		const title = meta?.title?.trim() ?? '';
		const artist = meta?.artist?.trim() ?? '';
		if (!title || !artist) {
			this.#clearDiscovered();
			return;
		}
		const key = `${artist}::${title}`;
		if (key === this.#discoveredKey) return;
		this.#discoveredKey = key;
		const token = ++this.#artworkRequest;
		this.discoveredArtwork = null;
		this.discoveredMeta = null;
		void api
			.recognitionSearch({ title, artist })
			.then((result) => {
				if (token !== this.#artworkRequest) return;
				if (this.current?.id !== stationId || this.#discoveredKey !== key) return;
				const best = result.candidates
					.filter((candidate) => candidate.artworkUrl && candidate.score >= 0.75)
					.sort((a, b) => b.score - a.score)[0];
				if (!best?.artworkUrl) {
					this.discoveredArtwork = null;
					this.discoveredMeta = null;
					return;
				}
				this.discoveredArtwork = best.artworkUrl;
				this.discoveredMeta = {
					title: best.title,
					artist: best.artist,
					album: best.album,
					score: best.score
				};
			})
			.catch(() => {
				if (token !== this.#artworkRequest) return;
				this.discoveredArtwork = null;
				this.discoveredMeta = null;
			});
	}

	#clearDiscovered() {
		this.#artworkRequest += 1;
		this.#discoveredKey = null;
		this.discoveredArtwork = null;
		this.discoveredMeta = null;
	}

	#mergeStation(station: RadioStation) {
		const exists = this.stations.some((item) => item.id === station.id);
		const next = exists
			? this.stations.map((item) => (item.id === station.id ? station : item))
			: [...this.stations, station];
		this.stations = sortStations(next);
		if (this.current?.id === station.id) this.current = station;
	}

	#recordPlayed(id: number) {
		void api
			.markRadioPlayed(id)
			.then(({ station }) => this.#mergeStation(station))
			.catch(() => {
				/* play counts are best-effort */
			});
	}

	#readLastStation(): number | null {
		if (!browser) return null;
		try {
			const raw = localStorage.getItem(LAST_STATION_KEY);
			if (!raw) return null;
			const value = Number(raw);
			return Number.isFinite(value) ? value : null;
		} catch {
			return null;
		}
	}

	#persistLastStation(id: number) {
		if (!browser) return;
		try {
			localStorage.setItem(LAST_STATION_KEY, String(id));
		} catch {
			/* ignore */
		}
	}

	#clearLastStation() {
		if (!browser) return;
		try {
			localStorage.removeItem(LAST_STATION_KEY);
		} catch {
			/* ignore */
		}
	}
}

export const radioStore = new RadioStore();

if (browser) {
	player.onBeforePlay(() => {
		if (radioStore.active || radioStore.playing) radioStore.stop();
	});
	player.setExternalTransport({
		isActive: () => radioStore.active && radioStore.current !== null,
		toggle: () => void radioStore.toggle(),
		toggleMute: () => radioStore.toggleMute()
	});
}
