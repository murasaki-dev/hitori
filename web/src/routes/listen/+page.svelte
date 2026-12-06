<script lang="ts">
	import { onMount, tick } from 'svelte';
	import {
		ChevronDown,
		ChevronUp,
		Download,
		Headphones,
		ListPlus,
		Pause,
		Play,
		Plus,
		SkipBack,
		SkipForward,
		Volume2,
		VolumeX,
		X
	} from 'lucide-svelte';
	import { formatTime } from '$lib/format';
	import { NextAudio, nearTrackEnd, releaseAudio } from '$lib/nextAudio';
	import Cover from '$lib/components/Cover.svelte';
	import type {
		DownloadRequest,
		DownloadStatus,
		GuestControl,
		GuestControlReceipt,
		GuestDiscoverResponse,
		GuestDownloadJob,
		GuestLyrics,
		GuestWallpaper,
		WebSearchResult,
		WebSearchSource
	} from '$lib/stores/api';

	type QueueTrack = {
		trackId: number;
		title: string;
		artist: string;
		album: string;
		durationSecs: number;
	};
	type RequestState = 'pending' | 'approved' | 'dismissed';
	type GuestRequest = { requestId: string; trackId: number; title: string; status: RequestState };
	const requestLabels = { pending: 'Pending', approved: 'Accepted', dismissed: 'Declined' };
	type Playback = {
		queue: QueueTrack[];
		trackId: number | null;
		queueIndex: number | null;
		positionSecs: number;
		playing: boolean;
		updatedAt: number;
		serverTime: number;
		revision: number;
	};
	type GuestPass = { roomId: string; guestToken: string; guestId: string; expiresAt: number; trusted: boolean };
	type GuestState = { state: Playback; trusted?: boolean; wallpaper?: GuestWallpaper };
	type RailTab = 'request' | 'discover';
	type DownloadIntent = 'download' | 'queue' | 'play';
	type QueueTab = 'queue' | 'lyrics';
	type LyricsLine = { time: number; text: string };
	type LyricsStatus = 'idle' | 'loading' | 'ready' | 'empty' | 'error';
	type Connection = 'loading' | 'ready' | 'joining' | 'connected' | 'reconnecting' | 'ended';

	const POLL_INTERVAL = 2000;
	const PLAYING_DRIFT = 1.25;
	const PAUSED_DRIFT = 0.25;
	const VOLUME_KEY = 'hitori-guest-volume';
	const QUEUE_TAB_KEY = 'hitori-guest-queue-tab';
	const discoverSourceOptions: { id: WebSearchSource; label: string }[] = [
		{ id: 'youtube', label: 'YouTube' },
		{ id: 'spotify', label: 'Spotify' },
		{ id: 'soundcloud', label: 'SoundCloud' }
	];
	let connection = $state<Connection>('loading');
	let inviteCode = $state('');
	let displayName = $state('');
	let searchQuery = $state('');
	let searching = $state(false);
	let searched = $state(false);
	let searchError = $state('');
	let requestMessage = $state('');
	let requestError = $state('');
	let requesting = $state<number | null>(null);
	let myRequests = $state<GuestRequest[]>([]);
	let focusRequestId = $state<number | null>(null);
	let nameError = $state('');
	let artworkUrl = $state<string | null>(null);
	let wallpaper = $state<GuestWallpaper | null>(null);
	let wallpaperUrl = $state<string | null>(null);
	let readingRequests = false;
	let requestVersion = 0;
	let results = $state<QueueTrack[]>([]);
	let playback = $state<Playback | null>(null);
	let trusted = $state(false);
	let roleRevoked = $state(false);
	let railTab = $state<RailTab>('request');
	let commandPending = $state(false);
	let commandError = $state('');
	let queueNotice = $state('');
	let queueError = $state('');
	let pendingMove = $state<{ trackId: number; direction: 'up' | 'down' } | null>(null);
	let pendingPlayTrack = $state<number | null>(null);
	let queueingId = $state<number | null>(null);
	let playingId = $state<number | null>(null);
	let queuedTracks = $state<Record<number, boolean>>({});
	let quickError = $state<{ trackId: number; message: string } | null>(null);
	let seekPreview = $state<number | null>(null);
	let syncRtt = $state<number | null>(null);
	let queueTab = $state<QueueTab>('queue');
	let lyricsStatus = $state<LyricsStatus>('idle');
	let lyricsSynced = $state<LyricsLine[]>([]);
	let lyricsPlain = $state('');
	let lyricsSource = $state<string | null>(null);
	let lyricsFor = $state<number | null>(null);
	let lyricsViewport = $state<HTMLElement | null>(null);
	let clockOffset = $state(0);
	let searchInput = $state<HTMLInputElement | null>(null);
	let discoverQuery = $state('');
	let discoverSources = $state<Record<WebSearchSource, boolean>>({ youtube: true, spotify: true, soundcloud: true });
	let discovering = $state(false);
	let discoverError = $state('');
	let discoverWarnings = $state<string[]>([]);
	let discoverResults = $state<WebSearchResult[]>([]);
	let discoverSearched = $state(false);
	let creatingDownload = $state<string | null>(null);
	let discoverDownloads = $state<Record<string, GuestDownloadJob>>({});
	let discoverIntents = $state<Record<string, DownloadIntent>>({});
	let discoverOutcomes = $state<Record<string, 'queued' | 'playing' | 'queue-failed' | undefined>>({});
	let discoverLimits = $state<Record<string, boolean>>({});
	let discoverCreateErrors = $state<Record<string, string>>({});
	let postActionPending = $state<Record<string, boolean>>({});
	let openIntentUrl = $state<string | null>(null);
	let intentFirstItem = $state<HTMLButtonElement | null>(null);
	let intentTrigger: HTMLButtonElement | null = null;
	const appliedIntents = new Set<string>();
	const discoverTimers = new Map<string, ReturnType<typeof setTimeout>>();
	const lyricsCache = new Map<number, GuestLyrics | 'empty'>();
	const lyricsPending = new Set<number>();
	const lyricsTokens = new Map<number, number>();
	let volume = $state(0.85);
	let muted = $state(false);
	let lastVolume = 0.85;
	let commandTimer: ReturnType<typeof setTimeout> | undefined;
	let pass: GuestPass | null = null;
	let notice = $state('');
	let audioError = $state('');
	let audioEnabled = $state(false);
	let elapsed = $state(0);
	let audio: HTMLAudioElement;
	const nextAudio = new NextAudio();
	let source = '';
	let pendingPlay: Promise<void> | null = null;
	let receivedAt = 0;
	let pollTimer: ReturnType<typeof setTimeout>;
	const requests = new Set<AbortController>();
	let disposed = false;

	const current = $derived(
		playback?.queueIndex != null ? playback.queue[playback.queueIndex] : null
	);
	const currentTrackId = $derived(current?.trackId ?? null);
	const transportDisabled = $derived(commandPending || connection !== 'connected' || !trusted);
	const trackControlsDisabled = $derived(transportDisabled || (playback?.queue.length ?? 0) === 0);
	const playPauseDisabled = $derived(transportDisabled || playback?.trackId == null);
	const syncHalf = $derived(syncRtt === null ? null : Math.round(syncRtt / 2));
	const syncQuality = $derived(syncHalf === null ? null : Math.max(syncHalf, Math.abs(Math.round(clockOffset))));
	const clockOffsetLabel = $derived((clockOffset >= 0 ? '+' : '') + Math.round(clockOffset) + ' ms');
	const volumePercent = $derived(Math.round((muted ? 0 : volume) * 100));
	const selectedDiscoverSources = $derived(
		discoverSourceOptions.filter((option) => discoverSources[option.id]).map((option) => option.id)
	);
	const seekDuration = $derived(current?.durationSecs ?? 0);
	const seekCurrent = $derived(seekPreview ?? (seekDuration > 0 ? Math.min(elapsed, seekDuration) : 0));
	const seekPercent = $derived(seekDuration > 0 ? Math.min(100, Math.max(0, (seekCurrent / seekDuration) * 100)) : 0);
	const canSeek = $derived(
		trusted && current !== null && seekDuration > 0 && connection === 'connected'
	);
	const lyricsTime = $derived.by(() => {
		// Tick with the audio clock, but derive the position from the
		// host-published timeline so lyrics never drift from the room.
		void elapsed;
		const state = playback;
		if (!state || state.trackId == null) return 0;
		if (!state.playing) return Math.max(0, state.positionSecs);
		const advance = Math.max(0, estimatedServerTime() - state.updatedAt) / 1000;
		return Math.max(0, state.positionSecs + advance);
	});
	const activeLyricIndex = $derived.by(() => {
		const lines = lyricsSynced;
		if (!lines.length) return -1;
		const time = lyricsTime;
		let low = 0;
		let high = lines.length - 1;
		let found = -1;
		while (low <= high) {
			const mid = (low + high) >> 1;
			if (lines[mid].time <= time) {
				found = mid;
				low = mid + 1;
			} else {
				high = mid - 1;
			}
		}
		return found;
	});
	const lyricsPlainLines = $derived.by(() => {
		const lines = lyricsPlain.split(/\r?\n/);
		while (lines.length && !lines[0].trim()) lines.shift();
		while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
		return lines;
	});

	$effect(() => {
		const session = pass;
		const trackId = currentTrackId;
		artworkUrl = null;
		if (!session || trackId == null) return;
		const controller = new AbortController();
		let objectUrl: string | undefined;
		void fetch(roomPath(session) + '/tracks/' + trackId + '/artwork', {
			headers: { Authorization: 'Bearer ' + session.guestToken },
			credentials: 'omit',
			cache: 'no-store',
			signal: controller.signal
		}).then(async (response) => {
			if (!response.ok || !response.headers.get('Content-Type')?.startsWith('image/')) return;
			const image = await response.blob();
			if (controller.signal.aborted) return;
			objectUrl = URL.createObjectURL(image);
			artworkUrl = objectUrl;
		}).catch(() => { /* Keep the default cover when artwork is unavailable. */ });
		return () => {
			controller.abort();
			if (objectUrl) URL.revokeObjectURL(objectUrl);
		};
	});

	$effect(() => {
		const session = pass;
		const descriptor = wallpaper;
		wallpaperUrl = null;
		if (!session || !descriptor || descriptor.kind === 'none') return;
		if (descriptor.kind === 'external') {
			if (descriptor.url) wallpaperUrl = descriptor.url;
			return;
		}
		if (descriptor.kind !== 'upload') return;
		const controller = new AbortController();
		let objectUrl: string | undefined;
		void fetch(roomPath(session) + '/wallpaper', {
			headers: { Authorization: 'Bearer ' + session.guestToken },
			credentials: 'omit',
			cache: 'no-store',
			signal: controller.signal
		}).then(async (response) => {
			if (!response.ok || !response.headers.get('Content-Type')?.startsWith('image/')) return;
			const image = await response.blob();
			if (controller.signal.aborted) return;
			objectUrl = URL.createObjectURL(image);
			wallpaperUrl = objectUrl;
		}).catch(() => { /* Silent fallback to the solid room background. */ });
		return () => {
			controller.abort();
			if (objectUrl) URL.revokeObjectURL(objectUrl);
		};
	});

	$effect(() => {
		if (!trusted && railTab === 'discover') railTab = 'request';
	});

	$effect(() => {
		void currentTrackId;
		seekPreview = null;
	});

	$effect(() => {
		const trackId = currentTrackId;
		if (trackId == null) {
			lyricsFor = null;
			lyricsStatus = 'idle';
			lyricsSynced = [];
			lyricsPlain = '';
			lyricsSource = null;
			return;
		}
		if (lyricsFor === trackId) return;
		lyricsFor = trackId;
		if (!showCachedLyrics(trackId)) {
			lyricsStatus = 'loading';
			lyricsSynced = [];
			lyricsPlain = '';
			lyricsSource = null;
		}
	});

	$effect(() => {
		const session = pass;
		const trackId = currentTrackId;
		void queueTab;
		if (!session || trackId == null) return;
		void loadLyrics(trackId, session);
	});

	$effect(() => {
		const index = activeLyricIndex;
		void currentTrackId;
		const viewport = lyricsViewport;
		if (queueTab !== 'lyrics' || !viewport || index < 0) return;
		const line = viewport.querySelector<HTMLElement>('[data-active="true"]');
		if (!line) return;
		const lineRect = line.getBoundingClientRect();
		const viewportRect = viewport.getBoundingClientRect();
		const top = viewport.scrollTop + (lineRect.top - viewportRect.top) -
			(viewport.clientHeight - lineRect.height) / 2;
		viewport.scrollTo({
			top: Math.max(0, top),
			behavior: prefersReducedMotion() ? 'auto' : 'smooth'
		});
	});

	onMount(() => {
		const root = document.documentElement;
		const previousTheme = root.dataset.theme;
		const previousScheme = root.style.colorScheme;
		// /listen is a standalone dark guest surface and never boots
		// appearanceStore. Ignore a cached light theme here so the dark room
		// panels keep the dark --ok/--warn tokens (Accepted/Declined contrast).
		root.dataset.theme = 'dark';
		root.style.colorScheme = 'dark';
		try {
			const saved = localStorage.getItem(VOLUME_KEY);
			if (saved !== null) {
				const parsed = Number(saved);
				if (Number.isFinite(parsed)) {
					volume = Math.min(1, Math.max(0, parsed));
					lastVolume = volume > 0 ? volume : 0.85;
					muted = volume === 0;
				}
			}
		} catch {
			/* Keep the default guest volume. */
		}
		try {
			const savedTab = sessionStorage.getItem(QUEUE_TAB_KEY);
			if (savedTab === 'queue' || savedTab === 'lyrics') queueTab = savedTab;
		} catch {
			/* Keep the default queue tab. */
		}
		audio = createAudio();
		applyVolume();
		try {
			inviteCode = decodeURIComponent(window.location.hash.slice(1));
		} catch {
			notice = 'This invite link is invalid. Ask the host for a new link.';
		}
		connection = 'ready';
		return () => {
			disposed = true;
			clearTimeout(pollTimer);
			for (const request of requests) request.abort();
			for (const discoverTimer of discoverTimers.values()) clearTimeout(discoverTimer);
			discoverTimers.clear();
			clearAudio();
			if (previousTheme === undefined) delete root.dataset.theme;
			else root.dataset.theme = previousTheme;
			root.style.colorScheme = previousScheme;
		};
	});

	async function guestRequest<T>(path: string, init: RequestInit = {}, timeoutMs = 8000) {
		const controller = new AbortController();
		requests.add(controller);
		const timeout = setTimeout(() => controller.abort(), timeoutMs);
		try {
			const response = await fetch(path, {
				...init,
				cache: 'no-store',
				credentials: 'omit',
				signal: controller.signal
			});
			if (!response.ok) {
				const payload = await response.json().catch(() => null);
				const message = typeof payload?.error === 'string' ? payload.error : 'Could not reach the room.';
				return { error: response.status, message } as const;
			}
			return { data: (await response.json()) as T } as const;
		} finally {
			clearTimeout(timeout);
			requests.delete(controller);
		}
	}

	function applyTrusted(value: boolean | undefined) {
		const next = value === true;
		if (trusted && !next) {
			roleRevoked = true;
			queueNotice = '';
			queueError = '';
			pendingMove = null;
			pendingPlayTrack = null;
			queueingId = null;
			playingId = null;
			queuedTracks = {};
			quickError = null;
			seekPreview = null;
			railTab = 'request';
			stopDiscoverPolling();
			discovering = false;
			discoverQuery = '';
			discoverResults = [];
			discoverSearched = false;
			discoverError = '';
			discoverWarnings = [];
			discoverDownloads = {};
			discoverIntents = {};
			discoverOutcomes = {};
			discoverLimits = {};
			discoverCreateErrors = {};
			postActionPending = {};
			appliedIntents.clear();
			openIntentUrl = null;
			intentFirstItem = null;
			intentTrigger = null;
			creatingDownload = null;
		}
		if (next) roleRevoked = false;
		trusted = next;
	}

	function applyWallpaper(next: GuestWallpaper | undefined) {
		if (!next) {
			if (wallpaper !== null) wallpaper = null;
			return;
		}
		if (!wallpaper || wallpaper.kind !== next.kind || wallpaper.url !== next.url) wallpaper = next;
	}

	async function join(event: SubmitEvent) {
		event.preventDefault();
		const name = displayName.trim();
		if (connection !== 'ready' || !inviteCode) return;
		if (!name || Array.from(name).length > 40) {
			nameError = 'Enter a display name with 1 to 40 characters.';
			return;
		}
		nameError = '';
		connection = 'joining';
		notice = '';
		audioEnabled = true;
		try {
			const result = await guestRequest<GuestPass & GuestState>('/api/listening/join', {
				method: 'POST',
				headers: { 'Content-Type': 'application/json' },
				body: JSON.stringify({ inviteCode, displayName: name })
			});
			if (disposed) return;
			if (result.error !== undefined) {
				notice = result.error === 401
					? 'This invite is invalid or has expired. Ask the host for a new link.'
					: result.message;
				connection = 'ready';
				return;
			}
			const { roomId, guestToken, guestId, expiresAt, state } = result.data;
			pass = { roomId, guestToken, guestId, expiresAt, trusted: result.data.trusted === true };
			applyTrusted(result.data.trusted);
			applyWallpaper(result.data.wallpaper);
			connection = 'connected';
			acceptState(state);
			void refreshRequests();
			schedulePoll();
		} catch {
			if (disposed) return;
			connection = 'ready';
			notice = 'Could not connect to the listening room. Try again.';
		}
	}

	async function roomAction<T>(suffix: string, trackId?: number) {
		const session = pass;
		if (!session || connection !== 'connected') return;
		const result = await guestRequest<T>(roomPath(session) + suffix, {
			...(trackId === undefined ? {} : { method: 'POST', body: JSON.stringify({ trackId }) }),
			headers: {
				Authorization: 'Bearer ' + session.guestToken,
				...(trackId === undefined ? {} : { 'Content-Type': 'application/json' })
			}
		});
		if (disposed || pass !== session) return;
		if (result.error === 401) {
			endSession(estimatedServerTime() >= session.expiresAt
				? 'This listening session has expired.'
				: 'The room closed or the host removed guest access.');
			return;
		}
		if (result.error !== undefined) throw new Error(result.message);
		return result.data;
	}

	async function searchLibrary(event: SubmitEvent) {
		event.preventDefault();
		const term = searchQuery.trim();
		if (!term || searching || connection !== 'connected') return;
		searching = true;
		searchError = '';
		searched = false;
		focusRequestId = null;
		results = [];
		try {
			const result = await roomAction<{ tracks: QueueTrack[] }>('/search?' + new URLSearchParams({ q: term }));
			if (!result) return;
			results = result.tracks;
			searched = true;
		} catch (caught) {
			searchError = caught instanceof Error ? caught.message : 'Could not search the library.';
		} finally {
			searching = false;
		}
	}

	function clearSearch() {
		searchQuery = '';
		results = [];
		searched = false;
		searchError = '';
		focusRequestId = null;
		searchInput?.focus();
	}

	function onSearchKeydown(event: KeyboardEvent) {
		if (event.key !== 'Escape') return;
		if (!searchQuery && !searched && !results.length) return;
		event.preventDefault();
		clearSearch();
	}

	async function refreshRequests() {
		if (readingRequests || requesting !== null) return;
		const version = requestVersion;
		readingRequests = true;
		try {
			const result = await roomAction<{ requests: GuestRequest[] }>('/requests');
			if (result && version === requestVersion) myRequests = result.requests;
		} catch {
			// Keep the last known decisions until the next room poll.
		} finally {
			readingRequests = false;
		}
	}

	function requestState(trackId: number) {
		return myRequests.find((item) => item.trackId === trackId)?.status;
	}

	function alreadyQueued(trackId: number) {
		return playback?.queue.some((track) => track.trackId === trackId) ?? false;
	}

	// The request button becomes a static status pill; move focus with it so
	// keyboard users do not land back on the page body.
	function focusStatus(node: HTMLElement, active: boolean) {
		if (active) node.focus({ preventScroll: true });
		return {
			update(next: boolean) {
				if (next) node.focus({ preventScroll: true });
			}
		};
	}

	async function requestTrack(track: QueueTrack) {
		if (requesting !== null || requestState(track.trackId) === 'pending' || alreadyQueued(track.trackId)) return;
		requesting = track.trackId;
		requestVersion += 1;
		requestMessage = '';
		requestError = '';
		try {
			const result = await roomAction<{ request: Omit<GuestRequest, 'status'> }>('/requests', track.trackId);
			if (!result) return;
			myRequests = [{ ...result.request, status: 'pending' }, ...myRequests.filter((item) => item.requestId !== result.request.requestId)];
			focusRequestId = track.trackId;
			requestMessage = 'Requested ' + track.title + '.';
		} catch (caught) {
			requestError = caught instanceof Error ? caught.message : 'Could not send the request.';
		} finally {
			requesting = null;
		}
	}

	async function sendControl(body: GuestControl): Promise<boolean> {
		const session = pass;
		if (!session || !trusted || commandPending || connection !== 'connected') return false;
		if ((body.action === 'previous' || body.action === 'next') && (playback?.queue.length ?? 0) === 0) return false;
		if ((body.action === 'play' || body.action === 'pause') && playback?.trackId == null) return false;
		commandPending = true;
		commandError = '';
		clearTimeout(commandTimer);
		commandTimer = setTimeout(() => {
			commandPending = false;
		}, 9000);
		try {
			const result = await guestRequest<GuestControlReceipt>(roomPath(session) + '/control', {
				method: 'POST',
				headers: { Authorization: 'Bearer ' + session.guestToken, 'Content-Type': 'application/json' },
				body: JSON.stringify(body)
			});
			if (disposed || pass !== session) return false;
			if (result.error !== undefined) {
				commandPending = false;
				clearTimeout(commandTimer);
				if (result.error === 403) {
					applyTrusted(false);
				} else if (result.error === 401) {
					endSession(estimatedServerTime() >= session.expiresAt
						? 'This listening session has expired.'
						: 'The room closed or the host removed guest access.');
				} else {
					commandError = result.message || 'Could not reach the host. Try again.';
				}
				return false;
			}
			// Keep the controls pending until the next revision (or the safety
			// timeout) so the mirror never flips optimistically.
			return true;
		} catch {
			if (!disposed && pass === session) {
				commandPending = false;
				clearTimeout(commandTimer);
				commandError = 'Could not reach the host. Try again.';
			}
			return false;
		}
	}

	async function moveTrack(track: QueueTrack, index: number, direction: 'up' | 'down') {
		if (!playback || commandPending || pendingMove) return;
		const toIndex = direction === 'up' ? index - 1 : index + 1;
		if (toIndex < 0 || toIndex >= playback.queue.length) return;
		queueError = '';
		queueNotice = 'Moving ' + track.title + ' ' + direction + '…';
		pendingMove = { trackId: track.trackId, direction };
		try {
			const sent = await sendControl({ action: 'move', trackId: track.trackId, toIndex });
			if (sent) {
				queueNotice = 'Move sent for ' + track.title + ' ' + direction + '.';
			} else if (commandError) {
				queueError = commandError;
				queueNotice = '';
			} else {
				queueNotice = '';
			}
		} finally {
			pendingMove = null;
		}
	}

	async function playTrackNow(track: QueueTrack) {
		if (transportDisabled || pendingPlayTrack !== null) return;
		queueError = '';
		queueNotice = 'Playing ' + track.title + '…';
		pendingPlayTrack = track.trackId;
		try {
			const sent = await sendControl({ action: 'playTrack', trackId: track.trackId });
			if (sent) {
				queueNotice = 'Play sent for ' + track.title + '.';
			} else if (commandError) {
				queueError = commandError;
				queueNotice = '';
			} else {
				queueNotice = '';
			}
		} finally {
			pendingPlayTrack = null;
		}
	}

	async function queueTrackQuick(track: QueueTrack) {
		if (!trusted || queueingId !== null || playingId !== null || commandPending) return;
		if (alreadyQueued(track.trackId) || queuedTracks[track.trackId]) return;
		quickError = null;
		queueingId = track.trackId;
		try {
			const sent = await sendControl({ action: 'queueTrack', trackId: track.trackId });
			if (sent) {
				queuedTracks = { ...queuedTracks, [track.trackId]: true };
			} else if (commandError) {
				quickError = { trackId: track.trackId, message: commandError };
			}
		} finally {
			queueingId = null;
		}
	}

	async function playNowQuick(track: QueueTrack) {
		if (!trusted || queueingId !== null || playingId !== null || commandPending) return;
		if (playback?.trackId === track.trackId) return;
		quickError = null;
		playingId = track.trackId;
		try {
			const sent = await sendControl({ action: 'playTrack', trackId: track.trackId });
			if (!sent && commandError) quickError = { trackId: track.trackId, message: commandError };
		} finally {
			playingId = null;
		}
	}

	function previewSeek(value: number) {
		if (!canSeek) return;
		seekPreview = Math.min(Math.max(0, value), seekDuration);
	}

	async function commitSeek() {
		if (!canSeek || seekPreview === null || commandPending) return;
		const target = Math.min(Math.max(0, seekPreview), seekDuration);
		const sent = await sendControl({ action: 'seek', positionSecs: target });
		if (!sent) seekPreview = null;
	}

	function selectQueueTab(tab: QueueTab) {
		queueTab = tab;
		try {
			sessionStorage.setItem(QUEUE_TAB_KEY, tab);
		} catch {
			/* Keep the in-memory tab for this visit. */
		}
	}

	function queueTabKeydown(event: KeyboardEvent) {
		if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight' && event.key !== 'Home' && event.key !== 'End') return;
		event.preventDefault();
		const tabs: QueueTab[] = ['queue', 'lyrics'];
		let index = tabs.indexOf(queueTab);
		if (event.key === 'Home') index = 0;
		else if (event.key === 'End') index = tabs.length - 1;
		else index = (index + (event.key === 'ArrowRight' ? 1 : tabs.length - 1) + tabs.length) % tabs.length;
		const next = tabs[index];
		selectQueueTab(next);
		void tick().then(() => document.getElementById('queue-tab-' + next)?.focus());
	}

	function prefersReducedMotion() {
		return typeof window !== 'undefined' &&
			typeof window.matchMedia === 'function' &&
			window.matchMedia('(prefers-reduced-motion: reduce)').matches;
	}

	function parseLrc(text: string): LyricsLine[] {
		const timestamp = /\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]/g;
		const lines: LyricsLine[] = [];
		for (const raw of text.split(/\r?\n/)) {
			const matches = [...raw.matchAll(timestamp)];
			if (!matches.length) continue;
			const content = raw.replace(timestamp, '').trim();
			for (const match of matches) {
				const minutes = Number(match[1]);
				const seconds = Number(match[2]);
				const fraction = match[3] ? Number('0.' + match[3]) : 0;
				if (!Number.isFinite(minutes) || !Number.isFinite(seconds) || !Number.isFinite(fraction)) continue;
				lines.push({ time: minutes * 60 + seconds + fraction, text: content });
			}
		}
		return lines.sort((a, b) => a.time - b.time);
	}

	function normaliseLyrics(payload: GuestLyrics): GuestLyrics | null {
		const synced = typeof payload.synced === 'string' && payload.synced.trim() ? payload.synced : null;
		const plain = typeof payload.plain === 'string' && payload.plain.trim() ? payload.plain : null;
		const source = typeof payload.source === 'string' && payload.source.trim() ? payload.source.trim() : null;
		return synced || plain ? { synced, plain, source } : null;
	}

	function applyLyricsPayload(payload: GuestLyrics) {
		const synced = payload.synced ? parseLrc(payload.synced) : [];
		lyricsSynced = synced;
		lyricsPlain = payload.plain ?? '';
		lyricsSource = payload.source;
		lyricsStatus = synced.length || lyricsPlain.trim() ? 'ready' : 'empty';
	}

	function showCachedLyrics(trackId: number): boolean {
		const cached = lyricsCache.get(trackId);
		if (cached === undefined) return false;
		if (cached === 'empty') {
			lyricsStatus = 'empty';
			lyricsSynced = [];
			lyricsPlain = '';
			lyricsSource = null;
		} else {
			applyLyricsPayload(cached);
		}
		return true;
	}

	async function loadLyrics(trackId: number, session: GuestPass, force = false) {
		const cached = lyricsCache.get(trackId);
		if (!force && cached !== undefined) {
			if (lyricsFor === trackId) showCachedLyrics(trackId);
			return;
		}
		if (!force && lyricsPending.has(trackId)) return;
		lyricsPending.add(trackId);
		const token = (lyricsTokens.get(trackId) ?? 0) + 1;
		lyricsTokens.set(trackId, token);
		if (lyricsFor === trackId && lyricsStatus !== 'ready') lyricsStatus = 'loading';
		try {
			const result = await guestRequest<GuestLyrics>(
				roomPath(session) + '/tracks/' + trackId + '/lyrics',
				{ headers: { Authorization: 'Bearer ' + session.guestToken } }
			);
			if (disposed || pass !== session) return;
			if ((lyricsTokens.get(trackId) ?? 0) !== token) return;
			if (result.error !== undefined) {
				if (result.error === 404) {
					lyricsCache.set(trackId, 'empty');
					if (lyricsFor === trackId) {
						lyricsStatus = 'empty';
						lyricsSynced = [];
						lyricsPlain = '';
						lyricsSource = null;
					}
				} else if (lyricsFor === trackId) {
					lyricsStatus = 'error';
					lyricsSynced = [];
					lyricsPlain = '';
					lyricsSource = null;
				}
				return;
			}
			const payload = normaliseLyrics(result.data);
			if (!payload) {
				lyricsCache.set(trackId, 'empty');
				if (lyricsFor === trackId) {
					lyricsStatus = 'empty';
					lyricsSynced = [];
					lyricsPlain = '';
					lyricsSource = null;
				}
				return;
			}
			lyricsCache.set(trackId, payload);
			if (lyricsFor === trackId) applyLyricsPayload(payload);
		} catch {
			if (!disposed && pass === session && lyricsFor === trackId &&
				(lyricsTokens.get(trackId) ?? 0) === token) {
				lyricsStatus = 'error';
				lyricsSynced = [];
				lyricsPlain = '';
				lyricsSource = null;
			}
		} finally {
			if ((lyricsTokens.get(trackId) ?? 0) === token) lyricsPending.delete(trackId);
		}
	}

	function retryLyrics() {
		if (pass && currentTrackId != null) void loadLyrics(currentTrackId, pass, true);
	}

	function applyVolume() {
		if (!audio) return;
		audio.volume = Math.min(1, Math.max(0, volume));
		audio.muted = muted;
	}

	function persistVolume() {
		try {
			localStorage.setItem(VOLUME_KEY, String(volume));
		} catch {
			/* Keep the in-memory preference. */
		}
	}

	function setVolume(next: number) {
		const value = Math.min(1, Math.max(0, next));
		volume = value;
		if (value > 0) {
			lastVolume = value;
			muted = false;
		} else {
			muted = true;
		}
		applyVolume();
		persistVolume();
	}

	function toggleMute() {
		if (muted) {
			muted = false;
			if (volume === 0) volume = lastVolume;
		} else {
			if (volume > 0) lastVolume = volume;
			muted = true;
		}
		applyVolume();
		persistVolume();
	}

	function stopDiscoverPolling() {
		for (const timer of discoverTimers.values()) clearTimeout(timer);
		discoverTimers.clear();
	}

	function sourceLabel(source: WebSearchSource) {
		return discoverSourceOptions.find((option) => option.id === source)?.label ?? source;
	}

	function toggleDiscoverSource(source: WebSearchSource) {
		discoverSources[source] = !discoverSources[source];
	}

	function jobLabel(status: DownloadStatus) {
		switch (status) {
			case 'queued':
			case 'downloading': return 'Downloading';
			case 'importing': return 'Importing';
			case 'matching': return 'Matching';
			case 'completed': return 'Added to host library';
			case 'failed': return 'Failed - retry';
			default: return 'Downloading';
		}
	}

	function jobPending(status: DownloadStatus) {
		return status === 'queued' || status === 'downloading' || status === 'importing' || status === 'matching';
	}

	function resultStatus(result: WebSearchResult): { label: string; tone: 'pending' | 'good' | 'bad' } | null {
		const url = result.url;
		if (discoverCreateErrors[url]) return { label: 'Failed - retry', tone: 'bad' };
		if (discoverLimits[url]) return { label: 'Limit reached', tone: 'bad' };
		if (creatingDownload === url) return { label: 'Creating', tone: 'pending' };
		const job = discoverDownloads[url];
		if (!job) return null;
		if (postActionPending[url]) return { label: 'Added to host library', tone: 'good' };
		const outcome = discoverOutcomes[url];
		if (outcome === 'queued') return { label: 'Queued on host', tone: 'good' };
		if (outcome === 'playing') return { label: 'Playing on host', tone: 'good' };
		if (outcome === 'queue-failed') return { label: 'Downloaded - queue failed', tone: 'bad' };
		if (job.status === 'completed') return { label: 'Added to host library', tone: 'good' };
		if (job.status === 'failed') return { label: 'Failed - retry', tone: 'bad' };
		return { label: jobLabel(job.status), tone: 'pending' };
	}

	function closeIntentMenu(returnFocus = true) {
		const trigger = intentTrigger;
		openIntentUrl = null;
		intentFirstItem = null;
		intentTrigger = null;
		if (returnFocus) void tick().then(() => trigger?.focus());
	}

	function toggleIntentMenu(result: WebSearchResult, event: MouseEvent) {
		if (openIntentUrl === result.url) {
			closeIntentMenu();
			return;
		}
		const job = discoverDownloads[result.url];
		if (
			creatingDownload !== null ||
			postActionPending[result.url] ||
			(job && jobPending(job.status)) ||
			job?.status === 'completed'
		) {
			return;
		}
		openIntentUrl = result.url;
		intentTrigger = event.currentTarget as HTMLButtonElement | null;
		void tick().then(() => intentFirstItem?.focus());
	}

	function intentMenuKeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			closeIntentMenu();
			return;
		}
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		event.preventDefault();
		const items = Array.from(
			(event.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>('[role="menuitem"]')
		);
		if (!items.length) return;
		const index = items.indexOf(document.activeElement as HTMLButtonElement);
		const next = event.key === 'ArrowDown'
			? (index + 1 + items.length) % items.length
			: index <= 0 ? items.length - 1 : index - 1;
		items[next]?.focus();
	}

	function chooseIntent(result: WebSearchResult, intent: DownloadIntent) {
		closeIntentMenu();
		void downloadDiscoverResult(result, intent);
	}

	function startDownload(result: WebSearchResult) {
		const job = discoverDownloads[result.url];
		const intent = job?.status === 'failed' ? (discoverIntents[result.url] ?? 'download') : 'download';
		void downloadDiscoverResult(result, intent);
	}

	async function applyDownloadIntent(
		resultUrl: string,
		trackId: number,
		intent: DownloadIntent,
		jobId: string,
		force = false
	) {
		if (intent === 'download') return;
		if (!force) {
			if (appliedIntents.has(jobId)) return;
			appliedIntents.add(jobId);
		}
		postActionPending = { ...postActionPending, [resultUrl]: true };
		try {
			const action = intent === 'play' ? 'playTrack' : 'queueTrack';
			const sent = await sendControl({ action, trackId });
			if (sent) {
				discoverOutcomes = {
					...discoverOutcomes,
					[resultUrl]: intent === 'play' ? 'playing' : 'queued'
				};
			} else {
				discoverOutcomes = { ...discoverOutcomes, [resultUrl]: 'queue-failed' };
			}
		} finally {
			postActionPending = { ...postActionPending, [resultUrl]: false };
		}
	}

	function retryPostAction(result: WebSearchResult) {
		const job = discoverDownloads[result.url];
		const intent = discoverIntents[result.url];
		if (!job || job.trackId == null || (intent !== 'queue' && intent !== 'play')) return;
		void applyDownloadIntent(result.url, job.trackId, intent, job.id, true);
	}

	async function searchDiscover(event: SubmitEvent) {
		event.preventDefault();
		const session = pass;
		const query = discoverQuery.trim();
		if (!session || !trusted || discovering || !query) return;
		if (query.length > 160) {
			discoverError = 'Search must be 160 characters or fewer.';
			return;
		}
		const sources = selectedDiscoverSources;
		if (!sources.length) {
			discoverError = 'Choose at least one source.';
			return;
		}
		discovering = true;
		discoverError = '';
		discoverWarnings = [];
		discoverResults = [];
		discoverSearched = false;
		try {
			const params = new URLSearchParams({ q: query, sources: sources.join(','), type: 'tracks' });
			const result = await guestRequest<GuestDiscoverResponse>(
				roomPath(session) + '/discover?' + params,
				{ headers: { Authorization: 'Bearer ' + session.guestToken } },
				30000
			);
			if (disposed || pass !== session) return;
			if (result.error !== undefined) {
				if (result.error === 403) {
					applyTrusted(false);
				} else if (result.error === 401) {
					endSession(estimatedServerTime() >= session.expiresAt
						? 'This listening session has expired.'
						: 'The room closed or the host removed guest access.');
				} else if (result.error === 429) {
					discoverError = 'Discover search is rate-limited. Try again shortly.';
				} else {
					discoverError = result.message || 'Could not search Discover. Try again.';
				}
				return;
			}
			discoverResults = result.data.results ?? [];
			discoverWarnings = result.data.warnings ?? [];
			discoverSearched = true;
		} catch (caught) {
			if (!disposed && pass === session) {
				const aborted = typeof caught === 'object' && caught !== null && (caught as { name?: unknown }).name === 'AbortError';
				discoverError = aborted
					? 'Discover search timed out. Try again.'
					: 'Could not reach the host. Try again.';
			}
		} finally {
			if (!disposed) discovering = false;
		}
	}

	async function downloadDiscoverResult(result: WebSearchResult, intent: DownloadIntent = 'download') {
		const session = pass;
		if (!session || !trusted || creatingDownload !== null) return;
		const existing = discoverDownloads[result.url];
		if (existing && jobPending(existing.status)) return;
		if (existing && existing.status === 'completed') return;
		discoverIntents = { ...discoverIntents, [result.url]: intent };
		discoverOutcomes = { ...discoverOutcomes, [result.url]: undefined };
		discoverLimits = { ...discoverLimits, [result.url]: false };
		discoverCreateErrors = { ...discoverCreateErrors, [result.url]: '' };
		postActionPending = { ...postActionPending, [result.url]: false };
		creatingDownload = result.url;
		discoverError = '';
		const body: DownloadRequest = {
			source: result.source,
			url: result.url,
			title: result.title,
			artist: result.artist,
			album: result.album,
			thumbnailUrl: result.thumbnailUrl,
			downloader: result.downloader
		};
		try {
			const response = await guestRequest<{ id: string; status: DownloadStatus }>(
				roomPath(session) + '/discover/download',
				{
					method: 'POST',
					headers: { Authorization: 'Bearer ' + session.guestToken, 'Content-Type': 'application/json' },
					body: JSON.stringify(body)
				},
				15000
			);
			if (disposed || pass !== session) return;
			if (response.error !== undefined) {
				if (response.error === 403) {
					applyTrusted(false);
				} else if (response.error === 401) {
					endSession(estimatedServerTime() >= session.expiresAt
						? 'This listening session has expired.'
						: 'The room closed or the host removed guest access.');
				} else if (response.error === 429) {
					discoverLimits = { ...discoverLimits, [result.url]: true };
				} else {
					discoverCreateErrors = {
						...discoverCreateErrors,
						[result.url]: response.message || 'Could not start the download.'
					};
				}
				return;
			}
			const job = response.data;
			discoverDownloads = {
				...discoverDownloads,
				[result.url]: { id: job.id, status: job.status, title: result.title, error: null, trackId: null }
			};
			scheduleDiscoverPoll(result.url, job.id);
		} catch {
			if (!disposed && pass === session) {
				discoverCreateErrors = { ...discoverCreateErrors, [result.url]: 'Could not reach the host. Try again.' };
			}
		} finally {
			if (!disposed) creatingDownload = null;
		}
	}

	function scheduleDiscoverPoll(resultUrl: string, jobId: string) {
		const existing = discoverTimers.get(resultUrl);
		if (existing) clearTimeout(existing);
		discoverTimers.set(resultUrl, setTimeout(() => void pollDiscoverJob(resultUrl, jobId), 1500));
	}

	async function pollDiscoverJob(resultUrl: string, jobId: string) {
		discoverTimers.delete(resultUrl);
		const session = pass;
		if (!session || disposed) return;
		try {
			const result = await guestRequest<GuestDownloadJob>(
				roomPath(session) + '/downloads/' + encodeURIComponent(jobId),
				{ headers: { Authorization: 'Bearer ' + session.guestToken } }
			);
			if (disposed || pass !== session) return;
			if (result.error !== undefined) {
				if (result.error === 403) {
					applyTrusted(false);
				} else if (result.error === 401) {
					endSession(estimatedServerTime() >= session.expiresAt
						? 'This listening session has expired.'
						: 'The room closed or the host removed guest access.');
				} else {
					const existing = discoverDownloads[resultUrl];
					discoverDownloads = {
						...discoverDownloads,
						[resultUrl]: {
							id: jobId,
							status: 'failed',
							title: existing?.title ?? 'Download',
							error: result.error === 404 ? 'Download job not found.' : 'Could not check the download status. Try again.',
							trackId: null
						}
					};
				}
				return;
			}
			const job = result.data;
			discoverDownloads = { ...discoverDownloads, [resultUrl]: job };
			if (job.status === 'completed') {
				const intent = discoverIntents[resultUrl] ?? 'download';
				if (job.trackId != null && intent !== 'download') {
					void applyDownloadIntent(resultUrl, job.trackId, intent, job.id);
				}
			} else if (job.status !== 'failed') {
				scheduleDiscoverPoll(resultUrl, jobId);
			}
		} catch {
			if (!disposed && pass === session) {
				const existing = discoverDownloads[resultUrl];
				discoverDownloads = {
					...discoverDownloads,
					[resultUrl]: {
						id: jobId,
						status: 'failed',
						title: existing?.title ?? 'Download',
						error: 'Could not reach the host. Try again.',
						trackId: null
					}
				};
			}
		}
	}

	function acceptState(state: Playback) {
		if (playback && state.revision < playback.revision) return;
		const advanced = playback === null || state.revision > playback.revision;
		playback = state;
		receivedAt = performance.now();
		syncAudio();
		if (advanced && commandPending) {
			commandPending = false;
			clearTimeout(commandTimer);
		}
		if (advanced) seekPreview = null;
	}

	function estimatedServerTime() {
		return playback ? playback.serverTime + (performance.now() - receivedAt) : 0;
	}

	function schedulePoll() {
		pollTimer = setTimeout(() => void poll(), POLL_INTERVAL);
	}

	async function poll() {
		const session = pass;
		if (!session || disposed) return;
		if (estimatedServerTime() >= session.expiresAt) {
			endSession('This listening session has expired.');
			return;
		}
		const started = performance.now();
		const sentWall = Date.now();
		try {
			const result = await guestRequest<GuestState>(
				roomPath(session) + '/state',
				{ headers: { Authorization: 'Bearer ' + session.guestToken } }
			);
			const rtt = performance.now() - started;
			if (disposed || pass !== session) return;
			if (result.error !== undefined) {
				syncRtt = null;
				if ([401, 403, 404, 410].includes(result.error)) {
					endSession(estimatedServerTime() >= session.expiresAt
						? 'This listening session has expired.'
						: 'The room closed or the host removed guest access.');
					return;
				}
				throw new Error(result.message);
			}
			connection = 'connected';
			acceptState(result.data.state);
			applyTrusted(result.data.trusted);
			applyWallpaper(result.data.wallpaper);
			syncRtt = rtt;
			clockOffset = result.data.state.serverTime - (sentWall + rtt / 2);
			void refreshRequests();
		} catch {
			if (disposed || pass !== session) return;
			syncRtt = null;
			connection = 'reconnecting';
			nextAudio.clear();
			audio.pause();
		}
		schedulePoll();
	}

	function endSession(message: string) {
		pass = null;
		playback = null;
		wallpaper = null;
		trusted = false;
		roleRevoked = false;
		railTab = 'request';
		commandPending = false;
		clearTimeout(commandTimer);
		commandError = '';
		queueNotice = '';
		queueError = '';
		pendingMove = null;
		pendingPlayTrack = null;
		queueingId = null;
		playingId = null;
		queuedTracks = {};
		quickError = null;
		seekPreview = null;
		lyricsFor = null;
		lyricsStatus = 'idle';
		lyricsSynced = [];
		lyricsPlain = '';
		lyricsSource = null;
		lyricsViewport = null;
		lyricsCache.clear();
		lyricsPending.clear();
		lyricsTokens.clear();
		syncRtt = null;
		clockOffset = 0;
		for (const discoverTimer of discoverTimers.values()) clearTimeout(discoverTimer);
		discoverTimers.clear();
		discovering = false;
		discoverQuery = '';
		discoverResults = [];
		discoverSearched = false;
		discoverError = '';
		discoverWarnings = [];
		discoverDownloads = {};
		discoverIntents = {};
		discoverOutcomes = {};
		discoverLimits = {};
		discoverCreateErrors = {};
		postActionPending = {};
		appliedIntents.clear();
		openIntentUrl = null;
		intentFirstItem = null;
		intentTrigger = null;
		creatingDownload = null;
		connection = 'ended';
		notice = message;
		audioError = '';
		clearAudio();
	}

	function roomPath(session: GuestPass) {
		return '/api/listening/guest/' + encodeURIComponent(session.roomId);
	}

	function clearAudio() {
		nextAudio.clear();
		if (!audio) return;
		audio.pause();
		if (!source) return;
		source = '';
		pendingPlay = null;
		audio.removeAttribute('src');
		audio.load();
	}

	function guestStream(session: GuestPass, trackId: number) {
		return roomPath(session) + '/tracks/' + trackId + '/stream?token=' + encodeURIComponent(session.guestToken);
	}

	function createAudio(element = new Audio()) {
		element.preload = 'metadata';
		element.addEventListener('loadedmetadata', () => { if (audio === element) syncAudio(); });
		element.addEventListener('timeupdate', () => { if (audio === element) elapsed = element.currentTime; });
		element.addEventListener('error', () => {
			if (audio !== element || !source) return;
			audioError = element.error?.code === 2
				? "The host's file is unavailable. Try again."
				: 'This track could not play.';
		});
		return element;
	}

	function syncAudio() {
		const state = playback;
		if (!pass || !state || state.trackId == null) {
			clearAudio();
			audioError = '';
			elapsed = 0;
			return;
		}
		if (connection !== 'connected') return;
		const track = state.queue[state.queueIndex ?? -1];
		if (!track || track.trackId !== state.trackId) {
			clearAudio();
			return;
		}
		let previousAudio: HTMLAudioElement | undefined;
		const nextSource = guestStream(pass, track.trackId);
		if (nextSource !== source) {
			audioError = '';
			pendingPlay = null;
			source = nextSource;
			const warmed = nextAudio.take(source);
			nextAudio.clear();
			if (warmed) {
				previousAudio = audio;
				audio = createAudio(warmed);
				releaseAudio(previousAudio);
				applyVolume();
			} else {
				audio.src = source;
			}
		}

		const advance = state.playing ? Math.max(0, estimatedServerTime() - state.updatedAt) / 1000 : 0;
		const duration = Number.isFinite(audio.duration) ? audio.duration : track.durationSecs;
		const target = Math.max(0, Math.min(duration || Infinity, state.positionSecs + advance));
		const drift = state.playing ? PLAYING_DRIFT : PAUSED_DRIFT;
		if (audio.readyState >= 1 && !audio.seeking && Math.abs(audio.currentTime - target) > drift) {
			audio.currentTime = target;
		}
		elapsed = audio.readyState >= 1 ? audio.currentTime : target;
		const upcoming = state.queue[(state.queueIndex ?? -1) + 1];
		nextAudio.warm(state.playing && audioEnabled && !audioError && upcoming && upcoming.trackId !== track.trackId && nearTrackEnd(target, duration)
			? guestStream(pass, upcoming.trackId) : null);

		if (!state.playing || !audioEnabled || audioError) {
			audio.pause();
			return;
		}
		if (audio.paused && !pendingPlay && !audio.ended) {
			const attempt = audio.play();
			pendingPlay = attempt;
			void attempt.catch((error) => {
				if (disposed || pendingPlay !== attempt || connection !== 'connected') return;
				if (error.name !== 'AbortError' && previousAudio) {
					const failed = audio;
					audio = previousAudio;
					pendingPlay = null;
					releaseAudio(failed);
					applyVolume();
					audio.src = source;
					syncAudio();
					return;
				}
				if (error.name === 'NotAllowedError') audioEnabled = false;
				else if (error.name !== 'AbortError') audioError = 'This track could not play.';
			}).finally(() => {
				if (pendingPlay === attempt) pendingPlay = null;
			});
		}
	}

	function enableAudio() {
		audioEnabled = true;
		syncAudio();
	}

	function retryAudio() {
		audioError = '';
		audio.load();
		enableAudio();
	}
</script>

<svelte:head>
	<title>Listening room | Hitori</title>
	<meta name="referrer" content="no-referrer" />
</svelte:head>

{#snippet audioControls()}
	{#if audioError}
		<p class="room-error" role="alert">{audioError}</p>
		<button class="tonal" type="button" onclick={retryAudio} disabled={connection === 'reconnecting'}>Retry audio</button>
	{:else if !audioEnabled}
		<button class="filled" type="button" onclick={enableAudio} disabled={connection === 'reconnecting'}>
			<Headphones size={16} /> Enable audio
		</button>
	{/if}
{/snippet}

{#snippet seekBar(full: boolean)}
	{#if current}
		<div class="seekstrip" class:full>
			<input
				class="seekrange"
				type="range"
				min="0"
				max={Math.max(1, seekDuration)}
				step="0.5"
				value={seekCurrent}
				style={`--fill: ${seekPercent}%`}
				aria-label="Seek in the current track"
				aria-valuetext={`${formatTime(seekCurrent)} of ${formatTime(seekDuration)}`}
				disabled={!canSeek}
				oninput={(event) => previewSeek(Number(event.currentTarget.value))}
				onpointerup={() => void commitSeek()}
				onchange={() => void commitSeek()}
			/>
			<div class="seektimes tabular" aria-hidden="true">
				<span>{formatTime(seekCurrent)}</span>
				<span>{formatTime(seekDuration)}</span>
			</div>
		</div>
	{/if}
{/snippet}

<main class="listening-screen">
	{#if wallpaperUrl}
		<div class="room-wallpaper" aria-hidden="true">
			<img src={wallpaperUrl} alt="" onerror={(event) => { (event.currentTarget as HTMLElement).hidden = true; }} />
			<div class="room-scrim"></div>
			<div class="room-topfade"></div>
		</div>
	{/if}
	<div class="room-shell">
		<header class="room-header">
			<img src="/logo.svg" alt="" width="40" height="40" />
			<h1>Listening room</h1>
			{#if trusted}<span class="pill accent djpill">DJ</span>{/if}
			{#if syncHalf !== null && syncQuality !== null && connection === 'connected'}
				<span
					class="pill syncchip"
					class:good={syncQuality < 150}
					class:warn={syncQuality >= 150 && syncQuality < 400}
					class:poor={syncQuality >= 400}
					title={`Round trip ${Math.round(syncRtt ?? 0)} ms · Clock offset ${clockOffsetLabel}`}
					aria-label={`Round trip ${Math.round(syncRtt ?? 0)} ms · Clock offset ${clockOffsetLabel}`}
				>Sync ~{syncHalf} ms</span>
			{/if}
		</header>

		{#if connection === 'connected' || connection === 'reconnecting'}
			<section class="now-listening current-card" aria-labelledby="room-track">
				{#if current}<div class="room-cover"><Cover src={artworkUrl} cls="room-image-fill" loading="eager" /></div>{/if}
				<div class="current-main">
					<p class="connection muted" role="status">
						{connection === 'reconnecting' ? 'Reconnecting…' : playback?.playing ? 'Host is playing' : current ? 'Host paused' : 'Waiting for the host'}
					</p>
					<h2 id="room-track">{current?.title ?? 'No track playing'}</h2>
					{#if current}
						<p class="track-detail muted">{current.artist}</p>
						<p class="time tabular">{formatTime(elapsed)} / {formatTime(current.durationSecs)}</p>
						{#if !trusted}{@render seekBar(false)}{/if}
					{/if}
					{#if !trusted}{@render audioControls()}{/if}
				</div>

				{#if trusted}
					<div class="djarea">
						<div
							class="transport"
							role="group"
							aria-label="Room playback"
							aria-busy={commandPending}
							aria-disabled={transportDisabled}
						>
							<button class="transportbtn" type="button" aria-label="Previous track" aria-disabled={trackControlsDisabled} onclick={() => void sendControl({ action: 'previous' })}>
								<SkipBack size={18} />
							</button>
							<button
								class="transportbtn primary"
								type="button"
								aria-label={playback?.playing ? 'Pause room' : 'Play room'}
								aria-disabled={playPauseDisabled}
								onclick={() => void sendControl({ action: playback?.playing ? 'pause' : 'play' })}
							>
								{#if playback?.playing}<Pause size={20} />{:else}<Play size={20} />{/if}
							</button>
							<button class="transportbtn" type="button" aria-label="Next track" aria-disabled={trackControlsDisabled} onclick={() => void sendControl({ action: 'next' })}>
								<SkipForward size={18} />
							</button>
							{#if commandPending}<span class="cmdspinner" aria-hidden="true"></span>{/if}
						</div>
						{#if commandError}<p class="room-error" role="alert">{commandError}</p>{/if}
					</div>
					{@render seekBar(true)}
					<div class="audioarea">{@render audioControls()}</div>
				{:else if roleRevoked}
					<p class="rolemessage" role="status">The host changed your role. Playback is host-controlled.</p>
				{/if}

				<div class="volumestrip" role="group" aria-label="Your audio">
					<span class="volumelabel">Your audio</span>
					<button class="iconbtn volumebtn" type="button" aria-label={muted ? 'Unmute audio' : 'Mute audio'} onclick={toggleMute}>
						{#if muted}<VolumeX size={18} />{:else}<Volume2 size={18} />{/if}
					</button>
					<input
						class="volumerange"
						type="range"
						min="0"
						max="1"
						step="0.01"
						value={muted ? 0 : volume}
						style={`--fill: ${volumePercent}%`}
						oninput={(event) => setVolume(Number(event.currentTarget.value))}
						aria-label="Your audio volume"
						aria-valuetext={`${volumePercent}%`}
					/>
					<span class="volumepct tabular">{volumePercent}%</span>
				</div>
			</section>

			<div class="room-grid">
				<section class="room-queue" aria-labelledby="room-queue">
					<h2 id="room-queue">Queue</h2>
					<div class="queuetabs" role="tablist" aria-label="Queue and lyrics">
						<button
							id="queue-tab"
							class="queuetab"
							class:active={queueTab === 'queue'}
							type="button"
							role="tab"
							aria-selected={queueTab === 'queue'}
							aria-controls="queue-panel"
							tabindex={queueTab === 'queue' ? 0 : -1}
							onclick={() => selectQueueTab('queue')}
							onkeydown={queueTabKeydown}
						>Queue</button>
						<button
							id="lyrics-tab"
							class="queuetab"
							class:active={queueTab === 'lyrics'}
							type="button"
							role="tab"
							aria-selected={queueTab === 'lyrics'}
							aria-controls="lyrics-panel"
							tabindex={queueTab === 'lyrics' ? 0 : -1}
							onclick={() => selectQueueTab('lyrics')}
							onkeydown={queueTabKeydown}
						>Lyrics</button>
					</div>
					<div
						id="queue-panel"
						class="queuepanel"
						role="tabpanel"
						aria-labelledby="queue-tab"
						hidden={queueTab !== 'queue'}
					>
						<div class="queuefeedback">
							{#if queueError}<p class="room-error" role="alert">{queueError}</p>{/if}
							<p class="queuenotice" role="status" aria-live="polite">{queueNotice}</p>
						</div>
						{#if playback?.queue.length}
							<ol>
								{#each playback.queue as track, index (track.trackId)}
									<li aria-current={index === playback.queueIndex ? 'true' : undefined}>
										<div class="queueinfo">
											<strong>{track.title}</strong>
											<span class="muted">{track.artist}</span>
											{#if index === playback.queueIndex}
												<span class="pill playingstate" class:paused={!playback.playing}>{playback.playing ? 'Playing' : 'Paused'}</span>
											{/if}
										</div>
										{#if trusted}
											<div class="queueactions">
												{#if index !== playback.queueIndex}
													<button
														class="queuebtn play"
														type="button"
														aria-label={'Play ' + track.title + ' now'}
														aria-busy={pendingPlayTrack === track.trackId}
														aria-disabled={transportDisabled || pendingPlayTrack !== null}
														onclick={() => void playTrackNow(track)}
													>
														{#if pendingPlayTrack === track.trackId}
															<span class="cmdspinner" aria-hidden="true"></span>
														{:else}
															<Play size={16} />
														{/if}
													</button>
												{/if}
												<button
													class="queuebtn"
													type="button"
													aria-label={'Move ' + track.title + ' up'}
													aria-busy={pendingMove?.trackId === track.trackId && pendingMove.direction === 'up'}
													aria-disabled={transportDisabled || pendingMove !== null || index === 0}
													onclick={() => void moveTrack(track, index, 'up')}
												>
													{#if pendingMove?.trackId === track.trackId && pendingMove.direction === 'up'}
														<span class="cmdspinner" aria-hidden="true"></span>
													{:else}
														<ChevronUp size={16} />
													{/if}
												</button>
												<button
													class="queuebtn"
													type="button"
													aria-label={'Move ' + track.title + ' down'}
													aria-busy={pendingMove?.trackId === track.trackId && pendingMove.direction === 'down'}
													aria-disabled={transportDisabled || pendingMove !== null || index === playback.queue.length - 1}
													onclick={() => void moveTrack(track, index, 'down')}
												>
													{#if pendingMove?.trackId === track.trackId && pendingMove.direction === 'down'}
														<span class="cmdspinner" aria-hidden="true"></span>
													{:else}
														<ChevronDown size={16} />
													{/if}
												</button>
											</div>
										{/if}
									</li>
								{/each}
							</ol>
						{:else}
							<p class="muted">The host’s queue is empty.</p>
						{/if}
					</div>
					<div
						id="lyrics-panel"
						class="queuepanel lyricspanel"
						role="tabpanel"
						aria-labelledby="lyrics-tab"
						hidden={queueTab !== 'lyrics'}
					>
						{#if currentTrackId == null}
							<p class="muted lyricempty" role="status">No track playing.</p>
						{:else if lyricsStatus === 'loading' || lyricsStatus === 'idle'}
							<p class="muted lyricempty" role="status">Loading lyrics…</p>
						{:else if lyricsStatus === 'empty'}
							<p class="muted lyricempty" role="status">No lyrics for this track.</p>
						{:else if lyricsStatus === 'error'}
							<p class="room-error lyricempty" role="alert">Could not load lyrics.</p>
							<button class="tonal lyricretry" type="button" onclick={retryLyrics}>Retry</button>
						{:else if lyricsSynced.length}
							<div class="lyricsscroll" bind:this={lyricsViewport} aria-label="Lyrics">
								<ol class="lyriclines">
									{#each lyricsSynced as line, index}
										<li
											class:active={index === activeLyricIndex}
											class:past={index < activeLyricIndex}
											data-active={index === activeLyricIndex ? 'true' : undefined}
										>{line.text || '♪'}</li>
									{/each}
								</ol>
							</div>
						{:else if lyricsPlainLines.length}
							<div class="lyricsscroll plainlyrics" aria-label="Lyrics">
								{#each lyricsPlainLines as line}
									<p>{line || '\u00a0'}</p>
								{/each}
							</div>
						{:else}
							<p class="muted lyricempty" role="status">No lyrics for this track.</p>
						{/if}
						{#if lyricsStatus === 'ready' && lyricsSource}
							<p class="lyricssource muted">Source: {lyricsSource}</p>
						{/if}
					</div>
				</section>

				<aside class="side-rail">
					<div class="railtabs" role="tablist" aria-label="Room panels">
						<button
							class="railtab"
							class:active={railTab === 'request'}
							type="button"
							role="tab"
							aria-selected={railTab === 'request'}
							aria-controls="rail-request-panel"
							onclick={() => (railTab = 'request')}
						> {trusted ? 'Library' : 'Request'}</button>
						{#if trusted}
							<button
								class="railtab"
								class:active={railTab === 'discover'}
								type="button"
								role="tab"
								aria-selected={railTab === 'discover'}
								aria-controls="rail-discover-panel"
								onclick={() => (railTab = 'discover')}
							>Discover</button>
						{/if}
					</div>

					<div
						id="rail-request-panel"
						class="railpanel"
						role="tabpanel"
						aria-label={trusted ? 'Play or queue' : 'Request a track'}
						hidden={railTab !== 'request'}
					>
						<h2 id="guest-requests">{trusted ? 'Play or queue' : 'Request a track'}</h2>
						{#if roleRevoked}
							<p class="rolemessage" role="status">The host changed your role. Playback is host-controlled.</p>
						{/if}
						<form class="room-search" onsubmit={searchLibrary}>
							<div class="searchlabel">
								<label for="guest-search">Search the host’s library</label>
								<span class="searchfield">
									<input
										id="guest-search"
										type="search"
										maxlength="100"
										bind:this={searchInput}
										bind:value={searchQuery}
										onkeydown={onSearchKeydown}
										required
									/>
									{#if searchQuery || searched || results.length}
										<button class="iconbtn searchclear" type="button" aria-label="Clear search" title="Clear search" onclick={clearSearch}>
											<X size={16} />
										</button>
									{/if}
								</span>
							</div>
							<button class="tonal" type="submit" disabled={searching || !searchQuery.trim() || connection !== 'connected'}>
								{searching ? 'Searching…' : 'Search'}
							</button>
						</form>
						{#if searchError}<p class="room-error" role="alert">{searchError}</p>{/if}
						{#if requestError}<p class="room-error" role="alert">{requestError}</p>{/if}
						{#if requestMessage}<p role="status">{requestMessage}</p>{/if}
						{#if searched && !results.length}<p class="muted" role="status">No matching tracks.</p>{/if}
						{#if results.length}
							<ul class="request-results">
								{#each results as track (track.trackId)}
									{@const queued = alreadyQueued(track.trackId)}
									{@const state = requestState(track.trackId)}
									<li class:djrow={trusted}>
										<div><strong>{track.title}</strong><span class="muted">{track.artist}{track.album ? ' · ' + track.album : ''}</span></div>
										{#if trusted}
											<div class="quickactions">
												<button
													class="tonal request-btn"
													type="button"
													aria-label={'Queue ' + track.title}
													aria-disabled={queueingId !== null || playingId !== null || commandPending || queued || Boolean(queuedTracks[track.trackId])}
													onclick={() => void queueTrackQuick(track)}
												>
													{#if queueingId === track.trackId}
														<span class="cmdspinner" aria-hidden="true"></span>
													{:else}
														<ListPlus size={14} />
													{/if}
													{queueingId === track.trackId
														? 'Queueing…'
														: queued
															? 'In queue'
															: queuedTracks[track.trackId]
																? 'Queued'
																: 'Queue'}
												</button>
												<button
													class="tonal request-play"
													type="button"
													aria-label={'Play ' + track.title + ' now'}
													aria-disabled={queueingId !== null || playingId !== null || commandPending || playback?.trackId === track.trackId}
													onclick={() => void playNowQuick(track)}
												>
													{#if playingId === track.trackId}
														<span class="cmdspinner" aria-hidden="true"></span>
													{:else}
														<Play size={14} />
													{/if}
													{playingId === track.trackId
														? 'Playing…'
														: playback?.trackId === track.trackId
															? playback.playing ? 'Playing' : 'Current'
															: 'Play now'}
												</button>
											</div>
											{#if quickError?.trackId === track.trackId}
												<p class="quickerror room-error" role="alert">{quickError.message}</p>
											{/if}
										{:else if queued}
											<span class="pill statuspill" tabindex="-1" use:focusStatus={focusRequestId === track.trackId} aria-live="polite">In queue</span>
										{:else if state === 'pending'}
											<span class="pill pending statuspill" tabindex="-1" use:focusStatus={focusRequestId === track.trackId} aria-live="polite">Pending</span>
										{:else if state === 'approved'}
											<span class="pill approved statuspill" tabindex="-1" use:focusStatus={focusRequestId === track.trackId} aria-live="polite">Accepted</span>
										{:else}
											<button
												class="tonal request-btn"
												type="button"
												aria-label={'Request ' + track.title}
												onclick={() => requestTrack(track)}
												disabled={requesting !== null || connection !== 'connected'}
											>
												<Plus size={14} />
												{requesting === track.trackId ? 'Sending…' : state === 'dismissed' ? 'Request again' : 'Request'}
											</button>
										{/if}
									</li>
								{/each}
							</ul>
						{/if}
						{#if myRequests.length}
							<h3>My requests</h3>
							<ul class="request-results" aria-live="polite">
								{#each myRequests as item (item.requestId)}
									<li><strong>{item.title}</strong><span class="pill {item.status}">{requestLabels[item.status]}</span></li>
								{/each}
							</ul>
						{/if}
					</div>

					{#if trusted}
						<div
							id="rail-discover-panel"
							class="railpanel"
							role="tabpanel"
							aria-label="DJ Discover"
							hidden={railTab !== 'discover'}
						>
							<h2>DJ Discover</h2>
							<p class="muted">Downloads go to the host library. Download, then queue or play it in the room.</p>
							<form class="discover-form" onsubmit={searchDiscover}>
								<div class="discover-sources" role="group" aria-label="Sources">
									<span class="discoverlegend">Sources</span>
									{#each discoverSourceOptions as source (source.id)}
										<button
											class="sourcepill"
											class:active={discoverSources[source.id]}
											type="button"
											aria-pressed={discoverSources[source.id]}
											onclick={() => toggleDiscoverSource(source.id)}
										>{source.label}</button>
									{/each}
								</div>
								{#if !selectedDiscoverSources.length}
									<p class="room-error" role="alert">Choose at least one source.</p>
								{/if}
								<label class="discover-query">
									Search
									<input type="search" maxlength="160" bind:value={discoverQuery} required />
								</label>
								<button class="tonal" type="submit" disabled={discovering || !discoverQuery.trim() || selectedDiscoverSources.length === 0}>
									{discovering ? 'Searching…' : 'Search'}
								</button>
							</form>
							{#if discoverError}<p class="room-error" role="alert">{discoverError}</p>{/if}
							{#if discoverWarnings.length}
								<ul class="discover-warnings" role="status">
									{#each discoverWarnings as warning}
										<li>{warning}</li>
									{/each}
								</ul>
							{/if}
							{#if discoverSearched && !discoverResults.length}
								<p class="muted" role="status">No results.</p>
							{/if}
							{#if discoverResults.length}
								<ul class="discover-results">
									{#each discoverResults as result (result.source + ':' + result.id)}
										{@const job = discoverDownloads[result.url]}
										{@const pending = job ? jobPending(job.status) : false}
										{@const status = resultStatus(result)}
										<li>
											<div class="discover-thumb">
												{#if result.thumbnailUrl}
													<img src={result.thumbnailUrl} alt="" loading="lazy" referrerpolicy="no-referrer" onerror={(event) => { (event.currentTarget as HTMLElement).hidden = true; }} />
												{:else}
													<span aria-hidden="true">♪</span>
												{/if}
											</div>
											<div class="discover-info">
												<strong>{result.title}</strong>
												<span class="muted">{result.artist}{result.album ? ' · ' + result.album : ''} · {sourceLabel(result.source)}</span>
												{#if status}
													<span
														class="pill discover-status"
														class:good={status.tone === 'good'}
														class:bad={status.tone === 'bad'}
														role="status"
													>{status.label}</span>
												{/if}
												{#if job?.error}<span class="room-error">{job.error}</span>{/if}
											</div>
											{#if discoverOutcomes[result.url] === 'queue-failed' && job?.trackId != null}
												<button
													class="tonal discover-retry"
													type="button"
													aria-label={'Retry queueing ' + result.title}
													onclick={() => retryPostAction(result)}
												>
													Retry
												</button>
											{:else}
												<div class="download-split">
													<button
														class="tonal discover-download"
														type="button"
														aria-busy={creatingDownload === result.url || pending}
														aria-disabled={creatingDownload !== null ||
															Boolean(openIntentUrl) ||
															pending ||
															postActionPending[result.url] ||
															(job?.status === 'completed' && discoverOutcomes[result.url] !== 'queue-failed')}
														onclick={() => startDownload(result)}
													>
														{#if creatingDownload === result.url || pending}
															<span class="cmdspinner" aria-hidden="true"></span>
														{:else if !job || job.status === 'failed'}
															<Download size={15} />
														{/if}
														{creatingDownload === result.url
															? 'Creating…'
															: job?.status === 'failed'
																? 'Retry'
																: job && jobPending(job.status)
																	? jobLabel(job.status)
																	: job?.status === 'completed'
																		? 'Added'
																		: 'Download to host'}
													</button>
													<button
														class="tonal discover-menu-toggle"
														type="button"
														aria-haspopup="menu"
														aria-expanded={openIntentUrl === result.url}
														aria-label={'Download options for ' + result.title}
														aria-disabled={creatingDownload !== null ||
															pending ||
															postActionPending[result.url] ||
															job?.status === 'completed'}
														onclick={(event) => toggleIntentMenu(result, event)}
													>
														<ChevronDown size={15} />
													</button>
													{#if openIntentUrl === result.url}
														<div
															class="intent-menu"
															role="menu"
															tabindex="-1"
															aria-label={'Download options for ' + result.title}
															onkeydown={intentMenuKeydown}
														>
															<button
																class="intent-item"
																type="button"
																role="menuitem"
																bind:this={intentFirstItem}
																onclick={() => chooseIntent(result, 'download')}
															>Download only</button>
															<button
																class="intent-item"
																type="button"
																role="menuitem"
																onclick={() => chooseIntent(result, 'queue')}
															>Download &amp; queue</button>
															<button
																class="intent-item"
																type="button"
																role="menuitem"
																onclick={() => chooseIntent(result, 'play')}
															>Download &amp; play</button>
														</div>
													{/if}
												</div>
											{/if}
										</li>
									{/each}
								</ul>
							{/if}
						</div>
					{/if}
				</aside>
			</div>
		{:else}
			<section class="now-listening">
				{#if connection === 'ended'}
					<h2>Session ended</h2>
					<p role="status">{notice} Ask the host for a new invite.</p>
				{:else if connection === 'loading'}
					<p class="muted" role="status">Checking your invite…</p>
				{:else if inviteCode}
					<h2>Listen with the host</h2>
					<p class="muted">Follow the host’s playback and see the shared queue.</p>
					{#if notice}<p class="room-error" role="alert">{notice}</p>{/if}
					<form class="join-form" onsubmit={join}>
						<label>
							Display name
							<input name="displayName" autocomplete="nickname" maxlength="40" required bind:value={displayName}
								aria-invalid={Boolean(nameError)} aria-describedby="display-name-help display-name-error"
								oninput={() => (nameError = '')} oninvalid={() => (nameError = 'Enter a display name.')} />
							<small id="display-name-help" class="muted">The host can see this name.</small>
						</label>
						<div id="display-name-error" class="room-error" aria-live="polite">{nameError}</div>
						<button class="filled" type="submit" disabled={connection === 'joining'}>
						<Headphones size={16} /> {connection === 'joining' ? 'Joining…' : 'Join listening room'}
						</button>
					</form>
				{:else}
					<h2>Invite needed</h2>
					<p>{notice || 'Open an invite link from the host to join a room.'}</p>
				{/if}
			</section>
		{/if}
	</div>

</main>

<style>
	.listening-screen {
		--room-surface: var(--md-sys-color-surface-container-high, #211c2b);
		/* Any accent (including a dark artwork-derived one) is mixed toward the
		   readable text color before being used as text or a focus ring. */
		--room-accent-text: color-mix(in srgb, var(--accent) 40%, var(--text));
		position: relative;
		height: 100dvh;
		overflow-y: auto;
		padding: clamp(16px, 2.4vw, 36px);
		background:
			radial-gradient(120% 90% at 50% 0%, rgb(42 31 62 / 0.5), transparent 62%),
			var(--hitori-window-bg, #100e15);
	}

	.room-wallpaper { position: fixed; inset: 0; z-index: 0; overflow: hidden; pointer-events: none; }
	.room-wallpaper img { display: block; width: 100%; height: 100%; object-fit: cover; }
	.room-scrim { position: absolute; inset: 0; background: rgb(0 0 0 / 0.58); }
	.room-topfade { position: absolute; inset: 0; background: linear-gradient(180deg, rgb(5 4 8 / 0.78), rgb(5 4 8 / 0.16) 38%, transparent 68%); }

	.room-shell {
		position: relative;
		z-index: 1;
		display: flex;
		flex-direction: column;
		gap: clamp(16px, 2vw, 24px);
		max-width: 1550px;
		min-height: 100%;
		margin-inline: auto;
	}

	:global(.room-image-fill) { width: 100%; height: 100%; object-fit: cover; }

	.current-card { display: flex; flex-wrap: wrap; align-items: center; gap: clamp(14px, 2.5vw, 26px); }
	.current-main { flex: 1 1 240px; min-width: 0; }
	.room-cover { flex: none; width: clamp(84px, 12vw, 148px); aspect-ratio: 1; overflow: hidden; border-radius: 12px; }

	.room-header {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px 12px;
	}
	.room-header h1 { min-width: 0; }
	.djpill { font-size: 10.5px; }
	.listening-screen .djpill {
		background: color-mix(in srgb, var(--accent) 16%, var(--surface-high));
		color: var(--room-accent-text);
	}
	.syncchip { margin-inline-start: auto; font-size: 10.5px; background: var(--surface-high); text-transform: none; letter-spacing: 0.1px; }
	.syncchip.good { color: var(--ok); }
	.syncchip.warn { color: var(--warn); }
	.syncchip.poor { color: var(--danger); }

	h1, h2, p { margin: 0; }
	h1 { font-size: 20px; }

	.now-listening {
		padding: clamp(16px, 2vw, 28px);
		border: 1px solid var(--line);
		border-inline-start: 3px solid var(--accent);
		border-radius: 16px;
		background: color-mix(in srgb, var(--room-surface) 94%, transparent);
		overflow-wrap: anywhere;
	}
	.now-listening h2 { font-size: clamp(22px, 4vw, 32px); line-height: 1.15; }
	.now-listening p, .now-listening button { margin-top: 12px; }
	.now-listening .connection { margin: 0 0 8px; }
	.now-listening .track-detail { margin-top: 5px; }
	.now-listening button { min-height: 44px; }

	.djarea { display: grid; flex: 1 1 100%; gap: 8px; margin-top: 4px; }
	.djarea button { margin-top: 0; }
	.transport { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
	.transportbtn {
		display: inline-grid;
		place-items: center;
		width: 44px;
		height: 44px;
		border: 1px solid var(--line-strong);
		border-radius: 50%;
		background: transparent;
		color: var(--text);
	}
	.transportbtn.primary {
		width: 52px;
		height: 52px;
		background: color-mix(in srgb, var(--accent) 24%, var(--room-surface));
		border-color: color-mix(in srgb, var(--accent) 50%, var(--line));
		color: var(--text);
	}
	.transportbtn:not([aria-disabled='true']):hover { background: color-mix(in srgb, var(--text) 8%, transparent); }
	.transportbtn[aria-disabled='true'] { opacity: 0.55; cursor: not-allowed; }
	.transportbtn[aria-disabled='true']:focus-visible { opacity: 1; }
	.cmdspinner {
		display: inline-block;
		width: 14px;
		height: 14px;
		border: 2px solid color-mix(in srgb, var(--text) 30%, transparent);
		border-top-color: var(--text);
		border-radius: 50%;
		animation: cmdturn 900ms linear infinite;
	}
	@keyframes cmdturn { to { transform: rotate(360deg); } }
	.audioarea { flex: 1 1 100%; }
	.rolemessage { flex: 1 1 100%; color: var(--warn); font-size: 12px; }

	.volumestrip {
		display: flex;
		align-items: center;
		flex: 1 1 100%;
		flex-wrap: wrap;
		gap: 8px;
		margin-top: 4px;
		padding-top: 10px;
		border-top: 1px solid var(--line);
	}
	.volumelabel { font-size: 11px; color: var(--muted); }
	.volumebtn { width: 44px; height: 44px; margin: 0; color: var(--text); }
	.now-listening .volumebtn { margin-top: 0; }
	.volumerange { flex: 1 1 120px; min-width: 80px; height: 44px; margin: 0; accent-color: var(--room-accent-text); }
	.volumerange::-webkit-slider-runnable-track {
		height: 4px;
		border-radius: 99px;
		background: linear-gradient(90deg, var(--room-accent-text) var(--fill, 50%), color-mix(in srgb, var(--text) 18%, transparent) var(--fill, 50%));
	}
	.volumerange::-webkit-slider-thumb {
		-webkit-appearance: none;
		width: 12px;
		height: 12px;
		margin-top: -4px;
		border-radius: 50%;
		background: var(--room-accent-text);
		box-shadow: 0 0 0 3px color-mix(in srgb, var(--room-accent-text) 16%, transparent);
	}
	.volumerange::-moz-range-track { height: 4px; border-radius: 99px; background: color-mix(in srgb, var(--text) 18%, transparent); }
	.volumerange::-moz-range-progress { height: 4px; border-radius: 99px; background: var(--room-accent-text); }
	.volumerange::-moz-range-thumb { width: 12px; height: 12px; border: 0; border-radius: 50%; background: var(--room-accent-text); }
	.volumepct { min-width: 38px; text-align: right; font-size: 11px; color: var(--muted); }

	.room-grid {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: clamp(16px, 2vw, 24px);
		align-items: start;
		min-width: 0;
	}
	.room-queue, .side-rail {
		min-width: 0;
		padding: clamp(14px, 2vw, 22px);
		border: 1px solid var(--line);
		border-radius: 16px;
		background: color-mix(in srgb, var(--room-surface) 94%, transparent);
	}
	.side-rail { display: flex; flex-direction: column; gap: 10px; }

	.railtabs { display: flex; gap: 6px; padding-bottom: 8px; border-bottom: 1px solid var(--line); }
	.railtab {
		min-height: 44px;
		padding: 0 14px;
		border-radius: 999px;
		color: var(--muted);
		font-size: 11px;
		font-weight: 600;
	}
	.railtab.active { background: color-mix(in srgb, var(--accent) 16%, transparent); color: var(--room-accent-text); }
	.railpanel { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
	.railpanel[hidden] { display: none; }
	.railpanel h2 { font-size: 16px; }
	.railpanel h3 { margin-top: 6px; font-size: 14px; }
	.railpanel > p { margin-top: 6px; }

	.room-error { color: var(--danger); }
	.join-form { max-width: 320px; margin-top: 16px; }
	.join-form input { min-height: 44px; font-size: 16px; }
	.join-form input[aria-invalid='true'] { border-color: var(--danger); }
	.join-form input[aria-invalid='true']:focus-visible { outline-color: var(--danger); }

	/* Accent-derived text on tinted surfaces and focus rings stay readable even
	   when the accent is a dark artwork color; solid fills use body text. */
	.listening-screen .tonal { color: var(--room-accent-text); }
	.listening-screen .filled {
		background: color-mix(in srgb, var(--accent) 24%, var(--room-surface));
		color: var(--text);
	}
	.listening-screen .textbtn:hover { color: var(--room-accent-text); }
	.listening-screen :where(button, input, [tabindex]):focus-visible {
		outline-color: var(--room-accent-text);
	}

	.room-search { display: flex; align-items: flex-end; flex-wrap: wrap; gap: 8px; }
	.searchlabel { display: flex; flex-direction: column; flex: 1 1 200px; gap: 7px; font-size: 12px; }
	.searchfield { position: relative; display: block; }
	.room-search input, .room-search button, .request-results button, .railpanel button { min-height: 44px; }
	.room-search input { width: 100%; padding-right: 48px; font-size: 16px; }
	.searchclear { position: absolute; right: 2px; top: 50%; transform: translateY(-50%); width: 44px; height: 44px; }
	.searchfield input::-webkit-search-cancel-button,
	.searchfield input::-webkit-search-decoration {
		-webkit-appearance: none;
		appearance: none;
		display: none;
	}
	.searchfield input::-ms-clear { display: none; }
	.request-results {
		list-style: none;
		margin: 4px 0 0;
		padding: 0;
		max-height: min(45vh, 360px);
		overflow-y: auto;
		overscroll-behavior: contain;
	}
	.request-results li { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 6px 12px; padding: 6px 0; border-bottom: 1px solid var(--line); }
	.request-results li > strong { overflow-wrap: anywhere; }
	.request-results li div { min-width: 0; overflow-wrap: anywhere; }
	.request-results li div span { display: block; }
	.request-results .statuspill { display: inline-flex; align-items: center; min-height: 32px; padding: 4px 10px; font-size: 10.5px; }
	.request-results .request-btn { min-height: 44px; padding: 0 12px; font-size: 11px; }
	.request-results .pill.approved { color: var(--ok); background: color-mix(in srgb, var(--ok) 15%, transparent); }
	.request-results .pill.dismissed { color: var(--danger); background: color-mix(in srgb, var(--danger) 15%, transparent); }
	.request-results .pill.pending { color: var(--room-accent-text); background: color-mix(in srgb, var(--accent) 15%, transparent); }
	.request-results .pill { font-size: 10.5px; }

	.discover-form { display: flex; flex-direction: column; gap: 10px; }
	.discover-sources { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
	.discoverlegend { flex-basis: 100%; font-size: 11px; color: var(--muted); }
	.sourcepill {
		min-height: 44px;
		padding: 0 12px;
		border: 1px solid var(--line-strong);
		border-radius: 999px;
		background: transparent;
		color: var(--text);
		font-size: 11px;
		font-weight: 600;
	}
	.sourcepill.active {
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		border-color: color-mix(in srgb, var(--accent) 40%, transparent);
		color: var(--room-accent-text);
	}
	.discover-query { display: flex; flex-direction: column; gap: 6px; font-size: 12px; }
	.discover-query input { min-height: 44px; font-size: 16px; }
	.discover-form .tonal { align-self: flex-start; }
	.discover-warnings { margin: 0; padding-left: 18px; color: var(--warn); font-size: 11px; }
	.discover-results {
		list-style: none;
		margin: 0;
		padding: 0;
		max-height: min(45vh, 360px);
		overflow-y: auto;
		overscroll-behavior: contain;
	}
	.discover-results li {
		display: grid;
		grid-template-columns: 48px minmax(0, 1fr);
		gap: 4px 10px;
		align-items: start;
		padding: 8px 0;
		border-bottom: 1px solid var(--line);
	}
	.discover-thumb { display: grid; place-items: center; width: 48px; height: 48px; overflow: hidden; border-radius: 8px; background: var(--surface-high); color: var(--muted); }
	.discover-thumb img { width: 100%; height: 100%; object-fit: cover; }
	.discover-info { display: flex; flex-direction: column; gap: 2px; min-width: 0; overflow-wrap: anywhere; }
	.discover-info strong { font-size: 12px; }
	.discover-info .muted { font-size: 11px; }
	.discover-info .pill { align-self: flex-start; margin-top: 3px; font-size: 10.5px; }
	.discover-info .pill.good { color: var(--ok); }
	.discover-info .pill.bad { color: var(--danger); }
	.discover-info .room-error { font-size: 11px; }
	.discover-download { grid-column: 1 / -1; justify-self: end; min-height: 44px; }
	.discover-download[aria-disabled='true'] { opacity: 0.55; cursor: not-allowed; }
	.discover-download[aria-disabled='true']:focus-visible { opacity: 1; }

	.room-queue h2 { font-size: 16px; margin-bottom: 8px; }
	.queuetabs { display: flex; gap: 4px; margin: -2px 0 8px; border-bottom: 1px solid var(--line); }
	.queuetab {
		min-height: 44px;
		padding: 0 14px;
		border: 0;
		border-bottom: 2px solid transparent;
		background: transparent;
		color: var(--muted);
		font-size: 12px;
		font-weight: 600;
	}
	.queuetab:hover { color: var(--text); }
	.queuetab.active { color: var(--room-accent-text); border-bottom-color: var(--room-accent-text); }
	.queuetab:focus-visible { outline: 2px solid var(--room-accent-text); outline-offset: -3px; }
	.queuepanel[hidden] { display: none; }
	.lyricsscroll {
		max-height: min(55vh, 520px);
		overflow-y: auto;
		overscroll-behavior: contain;
		padding: 4px 4px 10px;
		scroll-behavior: smooth;
	}
	.lyriclines { list-style: none; margin: 0; padding: 0; }
	.lyriclines li {
		padding: 6px 8px;
		border-radius: 8px;
		color: var(--muted);
		font-size: 13px;
		line-height: 1.45;
		overflow-wrap: anywhere;
	}
	.lyriclines li.past { color: color-mix(in srgb, var(--text) 52%, transparent); }
	.lyriclines li.active {
		color: var(--text);
		font-weight: 600;
		background: color-mix(in srgb, var(--accent) 14%, transparent);
	}
	.plainlyrics p { margin: 0 0 10px; color: var(--text); font-size: 13px; line-height: 1.5; overflow-wrap: anywhere; }
	.plainlyrics p:last-child { margin-bottom: 0; }
	.lyricempty { padding: 12px 4px; }
	.lyricretry { min-height: 44px; margin: 0 4px 8px; }
	.lyricssource {
		margin: 8px 4px 0;
		padding: 0;
		font-size: 10.5px;
		letter-spacing: 0.04em;
		text-transform: uppercase;
	}
	@media (prefers-reduced-motion: reduce) {
		.lyricsscroll { scroll-behavior: auto; }
	}
	.queuefeedback { display: grid; gap: 4px; margin-bottom: 6px; }
	.queuenotice { min-height: 0; }
	.room-queue ol { margin: 0; padding-inline-start: 2em; }
	.room-queue li { display: flex; flex-direction: column; gap: 6px; padding: 9px 6px; border-bottom: 1px solid var(--line); }
	.room-queue li[aria-current='true'] { color: var(--room-accent-text); }
	.queueinfo { display: flex; align-items: baseline; flex-wrap: wrap; gap: 2px 8px; min-width: 0; overflow-wrap: anywhere; }
	.queueinfo strong { overflow-wrap: anywhere; }
	.queueactions { display: flex; flex-wrap: wrap; gap: 6px; }
	.queuebtn {
		display: inline-grid;
		place-items: center;
		width: 44px;
		height: 44px;
		border: 1px solid var(--line-strong);
		border-radius: 10px;
		background: transparent;
		color: var(--text);
	}
	.queuebtn.play {
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		border-color: color-mix(in srgb, var(--accent) 40%, transparent);
		color: var(--room-accent-text);
	}
	.queuebtn[aria-disabled='true'] { opacity: 0.5; cursor: not-allowed; }
	.queuebtn[aria-disabled='true']:focus-visible { opacity: 1; }
	.playingstate {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		min-height: 44px;
		padding: 0 12px;
		border-radius: 10px;
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		color: var(--room-accent-text);
		font-size: 10.5px;
	}
	.playingstate.paused {
		background: color-mix(in srgb, var(--text) 10%, transparent);
		color: var(--muted);
	}

	.request-results li.djrow { grid-template-columns: minmax(0, 1fr); }
	.request-results li.djrow > div { width: 100%; }
	.request-results .quickactions {
		grid-column: 1 / -1;
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: 6px;
	}
	.request-results .quickactions .request-btn {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		white-space: nowrap;
	}
	.request-results .quickactions .request-play {
		background: color-mix(in srgb, var(--accent) 20%, transparent);
		border-color: color-mix(in srgb, var(--accent) 46%, transparent);
		color: var(--room-accent-text);
	}
	.request-results .quickactions [aria-disabled='true'] { opacity: 0.55; cursor: not-allowed; }
	.request-results .quickactions [aria-disabled='true']:focus-visible { opacity: 1; }
	.quickerror { grid-column: 1 / -1; margin: 0; font-size: 11px; }
	@media (min-width: 600px) {
		.request-results li.djrow { grid-template-columns: minmax(0, 1fr) auto; }
		.request-results li.djrow .quickactions { grid-column: auto; }
	}

	.seekstrip {
		display: grid;
		gap: 2px;
		flex: 1 1 100%;
		min-width: 0;
	}
	.seekstrip.full { margin-top: 2px; }
	.seekrange {
		-webkit-appearance: none;
		appearance: none;
		width: 100%;
		height: 44px;
		margin: 0;
		background: transparent;
		cursor: pointer;
	}
	.seekrange::-webkit-slider-runnable-track {
		height: 6px;
		border-radius: 3px;
		background: linear-gradient(
			to right,
			var(--room-accent-text) var(--fill),
			color-mix(in srgb, var(--text) 18%, transparent) var(--fill)
		);
	}
	.seekrange::-moz-range-track {
		height: 6px;
		border-radius: 3px;
		background: color-mix(in srgb, var(--text) 18%, transparent);
	}
	.seekrange::-moz-range-progress {
		height: 6px;
		border-radius: 3px;
		background: var(--room-accent-text);
	}
	.seekrange::-webkit-slider-thumb {
		-webkit-appearance: none;
		appearance: none;
		width: 16px;
		height: 16px;
		margin-top: -5px;
		border: 2px solid var(--room-surface);
		border-radius: 50%;
		background: var(--room-accent-text);
	}
	.seekrange::-moz-range-thumb {
		width: 16px;
		height: 16px;
		border: 2px solid var(--room-surface);
		border-radius: 50%;
		background: var(--room-accent-text);
	}
	.seekrange:disabled { cursor: not-allowed; opacity: 0.5; }
	.seekrange:disabled::-webkit-slider-thumb { background: var(--muted); }
	.seekrange:disabled::-moz-range-thumb { background: var(--muted); }
	.seektimes {
		display: flex;
		justify-content: space-between;
		font-size: 10.5px;
		color: var(--muted);
	}

	.discover-status { align-self: flex-start; }
	.download-split {
		grid-column: 1 / -1;
		justify-self: end;
		display: grid;
		grid-template-columns: minmax(0, auto) auto;
		position: relative;
	}
	.download-split .discover-download {
		grid-column: auto;
		justify-self: stretch;
		border-top-right-radius: 0;
		border-bottom-right-radius: 0;
	}
	.download-split .discover-menu-toggle {
		display: inline-grid;
		place-items: center;
		width: 44px;
		min-height: 44px;
		margin-left: -1px;
		padding: 0;
		border-top-left-radius: 0;
		border-bottom-left-radius: 0;
	}
	.download-split [aria-disabled='true'] { opacity: 0.55; cursor: not-allowed; }
	.download-split [aria-disabled='true']:focus-visible { opacity: 1; }
	.intent-menu {
		grid-column: 1 / -1;
		display: grid;
		margin-top: 4px;
		padding: 4px;
		border: 1px solid var(--line-strong);
		border-radius: 10px;
		background: var(--room-surface);
		box-shadow: 0 12px 30px rgba(0, 0, 0, 0.4);
	}
	.intent-item {
		min-height: 44px;
		padding: 0 12px;
		border: 0;
		border-radius: 8px;
		background: transparent;
		color: var(--text);
		font-size: 12px;
		text-align: left;
	}
	.intent-item:hover { background: color-mix(in srgb, var(--text) 8%, transparent); }
	.discover-retry { grid-column: 1 / -1; justify-self: end; min-height: 44px; }
	@media (max-width: 600px) {
		.download-split {
			justify-self: stretch;
			grid-template-columns: minmax(0, 1fr) 44px;
			width: 100%;
		}
	}

	@media (min-width: 900px) {
		.room-grid { grid-template-columns: minmax(0, 1fr) minmax(320px, 340px); }
	}
	@media (min-width: 1200px) {
		.room-grid { grid-template-columns: minmax(0, 1fr) minmax(360px, 400px); }
	}
	@media (min-width: 900px) and (min-height: 640px) {
		.listening-screen { height: 100dvh; overflow: hidden; }
		.room-shell { height: 100%; }
		.room-grid { flex: 1 1 auto; grid-template-rows: minmax(0, 1fr); align-items: stretch; min-height: 0; }
		.room-queue, .side-rail { min-height: 0; overflow-y: auto; overscroll-behavior: contain; }
	}
	@media (max-width: 899px) {
		.room-queue ol { max-height: min(55vh, 520px); overflow-y: auto; overscroll-behavior: contain; }
	}
	@media (max-width: 420px) {
		.listening-screen { padding: 14px; }
		.room-cover { width: 64px; }
		.current-main { flex-basis: 135px; }
	}
</style>
