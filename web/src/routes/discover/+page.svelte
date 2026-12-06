<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/stores';
	import {
		AlertTriangle,
		ChevronLeft,
		Compass,
		Download,
		ExternalLink,
		ListMusic,
		Loader2,
		Pause,
		Pencil,
		Play,
		RefreshCw,
		Search,
		Sparkles,
		X
	} from 'lucide-svelte';
	import {
		api,
		type AcquisitionTools,
		type DownloadFormat,
		type DownloadJob,
		type PlaylistPreviewResponse,
		type PlaylistPreviewTrack,
		type Provider,
		type SpotifyHomeResponse,
		type ToolProbe,
		type Track,
		type WebSearchResult
	} from '$lib/stores/api';
	import { downloadsStore } from '$lib/stores/downloads.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { radioStore } from '$lib/stores/radio.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatTime, timeAgo } from '$lib/format';
	import Cover from '$lib/components/Cover.svelte';

	type SourceFilter = 'all' | 'youtube' | 'spotify' | 'soundcloud';
	type SearchType = 'tracks' | 'playlists';
	type MobileTab = 'search' | 'downloads';
	type DiscoverTab = 'search' | 'spotify';

	const FORMATS: DownloadFormat[] = ['mp3', 'flac', 'opus', 'm4a', 'ogg', 'wav'];
	const SOURCE_OPTIONS: { value: SourceFilter; label: string }[] = [
		{ value: 'all', label: 'All' },
		{ value: 'youtube', label: 'YouTube' },
		{ value: 'spotify', label: 'Spotify' },
		{ value: 'soundcloud', label: 'SoundCloud' }
	];

	let tools = $state<AcquisitionTools | null>(null);
	let providers = $state<Provider[]>([]);
	let toolsLoading = $state(true);
	let toolsError = $state('');
	let query = $state('');
	let source = $state<SourceFilter>('all');
	let searchType = $state<SearchType>('tracks');
	let format = $state<DownloadFormat>(settingsStore.value.downloadFormat);
	let formatSynced = false;
	let results = $state<WebSearchResult[]>([]);
	let warnings = $state<string[]>([]);
	let warningsDismissed = $state(false);
	let searching = $state(false);
	let searched = $state(false);
	let searchError = $state('');
	let searchingSources = $state<string[]>([]);
	let searchToken = 0;
	let pendingTrackLink = '';
	let trackLookup = $state<'youtube' | 'spotify' | 'soundcloud' | null>(null);
	let mobileTab = $state<MobileTab>('search');
	let discoverTab = $state<DiscoverTab>('search');
	let spotifyHome = $state<SpotifyHomeResponse | null>(null);
	let spotifyHomeLoading = $state(false);
	let spotifyHomeError = $state('');
	let downloading = $state<string[]>([]);
	let playlistUrl = $state('');
	let preview = $state<PlaylistPreviewResponse | null>(null);
	let previewOpen = $state(false);
	let previewLoading = $state(false);
	let previewError = $state('');
	let previewToken = 0;
	let previewUrl = $state('');
	let previewFilter = $state('');
	let selectedPreviewUrls = $state<string[]>([]);
	let queueingPreview = $state(false);
	let downloadingTracks = $state<string[]>([]);
	let masterBox = $state<HTMLInputElement | null>(null);
	let cancellingQueued = $state(false);
	let retryingFailed = $state(false);

	const PREVIEW_SECONDS = 30;
	let previewAudio = $state<HTMLAudioElement | null>(null);
	let previewingUrl = $state<string | null>(null);
	let previewPlaying = $state(false);
	let previewCurrent = $state(0);
	let previewDuration = $state(0);

	// Radio's "Find on Discover" deep link. Apply once, only after Obscura is
	// ready, so it never overwrites a later manual search.
	let deepLinkQuery = $state('');
	let deepLinkApplied = false;

	const writable = $derived(tools?.libraryWritable ?? libraryStore.status?.libraryWritable ?? false);
	const isWritableKnown = $derived(tools !== null || libraryStore.status !== null);
	const obscuraReady = $derived(
		Boolean(tools?.obscura.available) && providerEnabled('obscura-browser')
	);
	const ytdlpReady = $derived(Boolean(tools?.ytdlp.available) && providerEnabled('yt-dlp'));
	const spotdlReady = $derived(Boolean(tools?.spotdl.available) && providerEnabled('spotdl'));
	const canSearch = $derived(obscuraReady && !toolsLoading);
	const filteredResults = $derived(
		trackLookup || source === 'all' ? results : results.filter((result) => result.source === source)
	);
	const resultNoun = $derived(!trackLookup && searchType === 'playlists' ? 'playlist' : 'track');
	const canSubmitSearch = $derived(canSearch || !!trackLinkSource(query.trim(), true) || !!providerUrl(query.trim()));
	const previewTracks = $derived(preview?.tracks ?? []);
	const visiblePreviewTracks = $derived.by(() => {
		const needle = previewFilter.trim().toLowerCase();
		if (!needle) return previewTracks;
		return previewTracks.filter((track) =>
			`${track.title} ${track.artist}`.toLowerCase().includes(needle)
		);
	});
	function isPreviewTrackInLibrary(track: PlaylistPreviewTrack) {
		if (track.existingTrackId != null) return true;
		const job = previewJobFor(track);
		return job?.status === 'completed' || job?.trackId != null;
	}

	const selectableVisiblePreviewTracks = $derived(
		visiblePreviewTracks.filter((track) => !isPreviewTrackInLibrary(track))
	);
	const selectedPreviewTracks = $derived(
		previewTracks.filter((track) => !isPreviewTrackInLibrary(track) && selectedPreviewUrls.includes(track.url))
	);
	const allVisibleSelected = $derived(
		selectableVisiblePreviewTracks.length > 0 &&
			selectableVisiblePreviewTracks.every((track) => selectedPreviewUrls.includes(track.url))
	);
	const someVisibleSelected = $derived(
		selectableVisiblePreviewTracks.some((track) => selectedPreviewUrls.includes(track.url))
	);
	const unqueuedPreviewTracks = $derived(
		previewTracks.filter((track) => {
			if (isPreviewTrackInLibrary(track)) return false;
			const job = previewJobFor(track);
			return !job || !isActiveJob(job);
		})
	);
	const canQueueTracks = $derived(writable && !queueingPreview);
	const previewTotal = $derived(previewDuration > 0 ? previewDuration : PREVIEW_SECONDS);
	const previewProgress = $derived(
		previewDuration > 0 ? Math.min(1, Math.max(0, previewCurrent / previewDuration)) : 0
	);
	const activeDownloads = $derived(downloadsStore.activeCount);
	const queuedDownloads = $derived(downloadsStore.queuedCount);
	const failedDownloads = $derived(downloadsStore.failedCount);
	const toolItems = $derived([
		{ id: 'obscura', label: 'Obscura', probe: tools?.obscura },
		{ id: 'ytdlp', label: 'yt-dlp', probe: tools?.ytdlp },
		{ id: 'spotdl', label: 'spotDL', probe: tools?.spotdl },
		{ id: 'ffmpeg', label: 'FFmpeg', probe: tools?.ffmpeg }
	]);

	onMount(() => {
		const linked = $page.url.searchParams.get('q')?.trim();
		if (linked) {
			deepLinkQuery = linked;
			query = linked;
		}
		if (!settingsStore.loaded) void settingsStore.load();
		if (!libraryStore.status) void libraryStore.refreshStatus();
		if (downloadsStore.loaded) void downloadsStore.refresh(true);
		else downloadsStore.ensureLoaded();
		void loadTools();

		const audio = new Audio();
		audio.preload = 'metadata';
		audio.addEventListener('timeupdate', onPreviewTime);
		audio.addEventListener('loadedmetadata', onPreviewMeta);
		audio.addEventListener('ended', onPreviewEnded);
		audio.addEventListener('error', onPreviewError);
		audio.addEventListener('play', onPreviewPlay);
		audio.addEventListener('pause', onPreviewPause);
		previewAudio = audio;
	});

	onDestroy(() => {
		searchToken += 1;
		previewToken += 1;
		stopPreview();
	});

	let playerPlayingBefore = false;
	let radioPlayingBefore = false;

	$effect(() => {
		const playing = player.playing;
		const radioPlaying = radioStore.playing;
		if (
			((playing && !playerPlayingBefore) || (radioPlaying && !radioPlayingBefore)) &&
			(previewingUrl || previewPlaying)
		) {
			stopPreview();
		}
		playerPlayingBefore = playing;
		radioPlayingBefore = radioPlaying;
	});

	$effect(() => {
		if (!formatSynced && settingsStore.loaded) {
			format = settingsStore.value.downloadFormat;
			formatSynced = true;
		}
	});

	$effect(() => {
		if (deepLinkApplied || !deepLinkQuery || (!providerUrl(deepLinkQuery) && !trackLinkSource(deepLinkQuery, true) && !canSearch)) return;
		deepLinkApplied = true;
		if (query.trim() && query.trim() !== deepLinkQuery) return;
		query = deepLinkQuery;
		void submitSearch();
	});

	$effect(() => {
		if (masterBox) masterBox.indeterminate = someVisibleSelected && !allVisibleSelected;
	});

	function providerEnabled(id: string) {
		const provider = providers.find((item) => item.id === id);
		return provider ? provider.enabled : true;
	}

	async function loadTools() {
		toolsLoading = true;
		toolsError = '';
		try {
			const [toolResult, providerResult] = await Promise.all([
				api.acquisitionTools(),
				api.providers().catch(() => null)
			]);
			tools = toolResult;
			if (providerResult) providers = providerResult.providers;
		} catch (caught) {
			toolsError = caught instanceof Error ? caught.message : 'Could not inspect server tools';
			tools = null;
		} finally {
			toolsLoading = false;
		}
	}

	function toolTooltip(probe: ToolProbe | undefined, label: string) {
		if (!probe) return `${label} status is being checked`;
		if (!probe.available) return `${label} is not installed on the Hitori server`;
		return `${label} available · ${probe.version || probe.command}`;
	}

	function toolClass(probe: ToolProbe | undefined) {
		if (!probe) return 'warn';
		return probe.available ? 'ok' : 'warn';
	}

	function providerLabel(id: string | null) {
		if (!id) return 'Provider';
		return (
			{
				musicbrainz: 'MusicBrainz',
				itunes: 'iTunes',
				deezer: 'Deezer'
			}[id.toLowerCase()] ?? id
		);
	}

	function formatLabel(value: string) {
		return value.toUpperCase();
	}

	function resultKey(result: WebSearchResult) {
		return `${result.source}:${result.id}`;
	}

	function activeJobFor(result: WebSearchResult) {
		return (
			downloadsStore.activeJobs.find(
				(job) =>
					job.sourceUrl === result.url ||
					(job.source === result.source && job.sourceTitle === result.title)
			) ?? null
		);
	}

	function sourceLabel(value: string) {
		return value === 'youtube'
			? 'YouTube'
			: value === 'spotify'
				? 'Spotify'
				: value === 'soundcloud'
					? 'SoundCloud'
					: value;
	}

	function toolForResult(result: WebSearchResult, fallback = false) {
		if (fallback) return 'yt-dlp';
		if (result.source === 'spotify') return 'spotdl';
		return 'yt-dlp';
	}

	function readyForDownloader(downloader: string) {
		return downloader === 'spotdl' ? spotdlReady : ytdlpReady;
	}

	function downloaderLabel(downloader: string) {
		return downloader === 'spotdl' ? 'spotDL' : 'yt-dlp';
	}

	function disabledReason(result: WebSearchResult, fallback = false) {
		if (!writable) return 'Library storage is read-only; downloads are disabled.';
		const downloader = toolForResult(result, fallback);
		if (!readyForDownloader(downloader)) {
			return `${downloaderLabel(downloader)} is missing or disabled in Providers.`;
		}
		return '';
	}

	function providerUrl(value: string): URL | null {
		if (!/^https?:\/\//i.test(value) || /\s/.test(value)) return null;
		const url = URL.canParse(value) ? new URL(value) : null;
		return url && !url.username && !url.password ? url : null;
	}

	function trackLinkSource(value: string, allowShort = false): 'youtube' | 'spotify' | 'soundcloud' | null {
		if (/^spotify:track:[A-Za-z0-9]{16,32}$/.test(value)) return 'spotify';
		const schemeless = /^(?:(?:www\.|m\.|music\.)?youtube\.com|youtu\.be|(?:open|play)\.spotify\.com|spotify\.(?:app\.)?link|(?:www\.|m\.|on\.)?soundcloud\.com)\//i.test(value);
		const url = providerUrl(schemeless ? 'https://' + value : value);
		if (!url || url.port) return null;
		const host = url.hostname;
		const path = url.pathname.replace(/\/$/, '');
		// A short share URL may point to a collection. Resolve it only on explicit submission.
		if (allowShort && /^\/[A-Za-z0-9_-]{1,128}$/.test(path)) {
			if (host === 'spotify.link' || host === 'spotify.app.link') return 'spotify';
			if (host === 'on.soundcloud.com') return 'soundcloud';
		}
		if (['youtube.com', 'www.youtube.com', 'm.youtube.com', 'music.youtube.com', 'youtu.be'].includes(host)) {
			const id = host === 'youtu.be' ? path.slice(1) :
				path === '/watch' ? url.searchParams.get('v') : path.match(/^\/(?:shorts|live|embed)\/([^/]+)$/)?.[1];
			return id && /^[A-Za-z0-9_-]{11}$/.test(id) ? 'youtube' : null;
		}
		if (['open.spotify.com', 'play.spotify.com'].includes(host) && /^\/(?:intl-[a-z-]+\/)?track\/[A-Za-z0-9]{16,32}$/.test(path)) {
			return 'spotify';
		}
		if (['soundcloud.com', 'www.soundcloud.com', 'm.soundcloud.com'].includes(host) &&
			/^\/[^/]+\/[^/]+(?:\/s-[A-Za-z0-9_-]+)?$/i.test(path) &&
			!/^\/[^/]+\/(?:sets|likes|tracks|albums|reposts|comments|spotlight|popular-tracks|followers|following)(?:\/|$)/i.test(path) &&
			!/^\/(?:discover|search|charts|you|pages|upload|stations|settings|stream|people|terms-of-use)\//i.test(path)) {
			return 'soundcloud';
		}
		return null;
	}

	function isPlaylistUrl(value: string): boolean {
		const url = providerUrl(value);
		if (!url) return false;
		const host = url.hostname;
		return (
			(['youtube.com', 'www.youtube.com', 'm.youtube.com', 'music.youtube.com', 'youtu.be'].includes(host) &&
				(url.pathname === '/playlist' || !!url.searchParams.get('list'))) ||
			(['open.spotify.com', 'play.spotify.com'].includes(host) && /^\/(?:intl-[a-z-]+\/)?playlist\//.test(url.pathname)) ||
			(['soundcloud.com', 'www.soundcloud.com', 'm.soundcloud.com'].includes(host) && /^\/[^/]+\/sets\/[^/]+/.test(url.pathname))
		);
	}

	function editSearch(value: string) {
		deepLinkApplied = true;
		if (pendingTrackLink && pendingTrackLink !== value.trim()) {
			searchToken += 1;
			pendingTrackLink = '';
			searching = false;
			searched = false;
			trackLookup = null;
		}
	}

	function clearSearch() {
		deepLinkApplied = true;
		query = '';
		searchToken += 1;
		pendingTrackLink = '';
		searching = false;
		searched = false;
		trackLookup = null;
		results = [];
		warnings = [];
		warningsDismissed = false;
		searchError = '';
		closePreview();
	}

	function pasteSearch(event: ClipboardEvent) {
		const input = event.currentTarget as HTMLInputElement;
		const q = event.clipboardData?.getData('text/plain').trim();
		if (!q || !trackLinkSource(q)) return;
		if (input.value && (input.selectionStart !== 0 || input.selectionEnd !== input.value.length)) return;
		event.preventDefault();
		editSearch(q);
		query = q;
		void submitSearch();
	}

	async function submitSearch() {
		const q = query.trim();
		if (!q) {
			clearSearch();
			searchError =
				searchType === 'playlists'
					? 'Enter a playlist name or paste a YouTube, Spotify, or SoundCloud link.'
					: 'Enter a song, artist, or album, or paste a track link.';
			return;
		}
		const provider = trackLinkSource(q, true);
		if (!provider && isPlaylistUrl(q)) {
			searchError = '';
			await loadPlaylistPreview(q);
			return;
		}
		if (!provider && providerUrl(q)) {
			searchToken += 1;
			pendingTrackLink = '';
			searching = false;
			trackLookup = null;
			closePreview();
			results = [];
			warnings = [];
			searchError = 'Paste a track or playlist link from YouTube, Spotify, or SoundCloud.';
			return;
		}
		if ((!provider && !canSearch) || pendingTrackLink === q) return;
		const token = ++searchToken;
		pendingTrackLink = provider ? q : '';
		const selectedSources: ('youtube' | 'spotify' | 'soundcloud')[] =
			source === 'all' ? ['youtube', 'spotify', 'soundcloud'] : [source];
		closePreview();
		trackLookup = provider;
		if (trackLookup) {
			mobileTab = 'search';
			results = [];
		}
		searching = true;
		searchError = '';
		searchingSources = selectedSources;
		searched = true;
		warnings = [];
		warningsDismissed = false;
		try {
			const response = await api.webSearch({
				q: provider && !providerUrl(q) && !q.startsWith('spotify:track:') ? 'https://' + q : q,
				sources: provider ? undefined : selectedSources,
				type: !provider && searchType === 'playlists' ? 'playlists' : undefined
			});
			if (token !== searchToken) return;
			results = response.results;
			warnings = response.warnings;
			searchingSources = response.sourcesUsed;
		} catch (caught) {
			if (token !== searchToken) return;
			results = [];
			warnings = [];
			searchError = caught instanceof Error ? caught.message : provider ? 'Could not look up this track link' : 'Web search failed';
		} finally {
			if (token === searchToken) {
				pendingTrackLink = '';
				searching = false;
			}
		}
	}

	function selectSearchType(next: SearchType) {
		if (next === searchType) return;
		searchToken += 1;
		pendingTrackLink = '';
		searching = false;
		trackLookup = null;
		searchType = next;
		results = [];
		searched = false;
		warnings = [];
		warningsDismissed = false;
		searchError = '';
		closePreview();
		if (query.trim()) void submitSearch();
	}

	async function queueDownload(result: WebSearchResult, fallback = false) {
		if (!writable) return;
		const key = resultKey(result) + (fallback ? ':fallback' : '');
		const existing = activeJobFor(result);
		if (existing || downloading.includes(key)) return;
		const downloader = toolForResult(result, fallback) as 'yt-dlp' | 'spotdl';
		if (!readyForDownloader(downloader)) return;
		downloading = [...downloading, key];
		try {
			const job = await downloadsStore.enqueue({
				source: result.source,
				url: result.url,
				title: result.title,
				artist: result.artist,
				album: result.album,
				thumbnailUrl: result.thumbnailUrl,
				downloader,
				audioFormat: format,
				autoMatch: settingsStore.value.autoMatchDownloads,
				writeFileTags: settingsStore.value.writeTagsToFiles && writable,
				organizeFile: settingsStore.value.organizeDownloads && writable
			});
			toast.success(`Queued “${job.sourceTitle}” via ${downloaderLabel(job.downloader)}`);
			mobileTab = 'downloads';
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not queue this download');
		} finally {
			downloading = downloading.filter((item) => item !== key);
		}
	}

	function stopPreview() {
		const audio = previewAudio;
		previewingUrl = null;
		previewPlaying = false;
		previewCurrent = 0;
		previewDuration = 0;
		if (!audio) return;
		audio.pause();
		audio.removeAttribute('src');
		audio.load();
	}

	function onPreviewPlay() {
		previewPlaying = true;
	}

	function onPreviewPause() {
		previewPlaying = false;
	}

	function onPreviewTime() {
		const audio = previewAudio;
		if (!audio) return;
		previewCurrent = Number.isFinite(audio.currentTime) ? audio.currentTime : 0;
		if (Number.isFinite(audio.duration) && audio.duration > 0) {
			previewDuration = Math.min(audio.duration, PREVIEW_SECONDS);
		}
		if (previewingUrl && audio.currentTime >= PREVIEW_SECONDS) stopPreview();
	}

	function onPreviewMeta() {
		const audio = previewAudio;
		if (!audio) return;
		if (Number.isFinite(audio.duration) && audio.duration > 0) {
			previewDuration = Math.min(audio.duration, PREVIEW_SECONDS);
		}
	}

	function onPreviewEnded() {
		stopPreview();
	}

	function onPreviewError() {
		if (!previewingUrl) return;
		toast.error('Audio preview failed to load');
		stopPreview();
	}

	async function togglePreviewPlayback(track: PlaylistPreviewTrack) {
		const source = track.previewUrl;
		const audio = previewAudio;
		if (!source || !audio) return;
		const active = previewingUrl === track.url;

		if (active && previewPlaying) {
			audio.pause();
			return;
		}

		if (player.playing) player.pause();
		if (radioStore.playing) radioStore.pause();

		if (!active) {
			stopPreview();
			audio.src = source;
			audio.currentTime = 0;
			previewingUrl = track.url;
			previewCurrent = 0;
			previewDuration = PREVIEW_SECONDS;
		}

		try {
			await audio.play();
		} catch {
			if (previewingUrl === track.url) {
				toast.error('Could not play this audio preview');
				stopPreview();
			}
		}
	}

	async function previewPlaylistFromBar(event: SubmitEvent) {
		event.preventDefault();
		const url = playlistUrl.trim();
		if (!url || previewLoading) return;
		await loadPlaylistPreview(url);
	}

	function closePreview() {
		stopPreview();
		previewToken += 1;
		previewOpen = false;
		previewLoading = false;
		previewError = '';
		preview = null;
		previewUrl = '';
		previewFilter = '';
		selectedPreviewUrls = [];
	}

	async function loadPlaylistPreview(url: string) {
		const trimmed = url.trim();
		if (!trimmed) return;
		searchToken += 1;
		pendingTrackLink = '';
		searching = false;
		stopPreview();
		const token = ++previewToken;
		mobileTab = 'search';
		previewOpen = true;
		previewLoading = true;
		previewError = '';
		preview = null;
		previewUrl = trimmed;
		playlistUrl = trimmed;
		previewFilter = '';
		selectedPreviewUrls = [];
		try {
			const response = await api.previewPlaylist(trimmed);
			if (token !== previewToken) return;
			preview = response;
		} catch (caught) {
			if (token !== previewToken) return;
			previewError = caught instanceof Error ? caught.message : 'Could not load this playlist';
		} finally {
			if (token === previewToken) previewLoading = false;
		}
	}

	function previewJobFor(track: PlaylistPreviewTrack) {
		return downloadsStore.jobs.find((job) => job.sourceUrl === track.url) ?? null;
	}

	function previewTrackDownloader(track: PlaylistPreviewTrack, fallback = false) {
		return fallback ? 'yt-dlp' : track.downloader;
	}

	function previewTrackReason(track: PlaylistPreviewTrack, fallback = false) {
		if (!writable) return 'Library storage is read-only; downloads are disabled.';
		const downloader = previewTrackDownloader(track, fallback);
		if (!readyForDownloader(downloader)) {
			return `${downloaderLabel(downloader)} is missing or disabled in Providers.`;
		}
		return '';
	}

	function togglePreviewTrack(track: PlaylistPreviewTrack) {
		if (track.existingTrackId != null) return;
		selectedPreviewUrls = selectedPreviewUrls.includes(track.url)
			? selectedPreviewUrls.filter((url) => url !== track.url)
			: [...selectedPreviewUrls, track.url];
	}

	function toggleAllVisiblePreviewTracks() {
		if (!selectableVisiblePreviewTracks.length) return;
		const visible = selectableVisiblePreviewTracks.map((track) => track.url);
		if (allVisibleSelected) {
			selectedPreviewUrls = selectedPreviewUrls.filter((url) => !visible.includes(url));
			return;
		}
		selectedPreviewUrls = [
			...new Set([...selectedPreviewUrls, ...visible])
		];
	}

	function clearPreviewSelection() {
		selectedPreviewUrls = [];
	}

	async function queuePreviewTracks(tracks: PlaylistPreviewTrack[]) {
		if (!writable || !preview || !tracks.length || queueingPreview) return;
		queueingPreview = true;
		const token = previewToken;
		const queuedUrls = new Set(tracks.map((track) => track.url));
		try {
			const result = await api.queuePlaylist({
				url: preview.playlist.url,
				playlistName: preview.playlist.name,
				tracks: tracks.map((track) => ({
					url: track.url,
					title: track.title,
					artist: track.artist,
					thumbnailUrl: track.thumbnailUrl,
					downloader: track.downloader
				})),
				audioFormat: format,
				autoMatch: settingsStore.value.autoMatchDownloads,
				writeFileTags: settingsStore.value.writeTagsToFiles && writable,
				organizeFile: settingsStore.value.organizeDownloads && writable
			});
			const count = result.playlist.count;
			const skipped = result.playlist.skippedCount ?? 0;
			const skippedMessage = skipped
				? `Skipped ${skipped} track${skipped === 1 ? '' : 's'} already in your library.`
				: '';
			if (token === previewToken) {
				selectedPreviewUrls = selectedPreviewUrls.filter((url) => !queuedUrls.has(url));
			}
			if (count === 0) {
				toast.push(skippedMessage || 'No tracks were queued.');
				return;
			}
			toast.success(
				`Queued ${count} track${count === 1 ? '' : 's'} from ${result.playlist.name}.${skippedMessage ? ` ${skippedMessage}` : ''}`
			);
			await downloadsStore.refresh(true);
			mobileTab = 'downloads';
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not queue these tracks');
		} finally {
			queueingPreview = false;
		}
	}

	function queueSelectedPreviewTracks() {
		void queuePreviewTracks(selectedPreviewTracks);
	}

	function queueAllPreviewTracks() {
		void queuePreviewTracks(unqueuedPreviewTracks);
	}

	async function downloadPreviewTrack(track: PlaylistPreviewTrack, fallback = false) {
		const downloader = previewTrackDownloader(track, fallback);
		if (
			!writable ||
			!readyForDownloader(downloader) ||
			track.existingTrackId != null ||
			previewJobFor(track) ||
			downloadingTracks.includes(track.url)
		) {
			return;
		}
		downloadingTracks = [...downloadingTracks, track.url];
		try {
			const job = await downloadsStore.enqueue({
				source: track.source,
				url: track.url,
				title: track.title,
				artist: track.artist,
				thumbnailUrl: track.thumbnailUrl,
				downloader,
				audioFormat: format,
				autoMatch: settingsStore.value.autoMatchDownloads,
				writeFileTags: settingsStore.value.writeTagsToFiles && writable,
				organizeFile: settingsStore.value.organizeDownloads && writable
			});
			toast.success(`Queued “${job.sourceTitle}” via ${downloaderLabel(job.downloader)}`);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not queue this track');
		} finally {
			downloadingTracks = downloadingTracks.filter((url) => url !== track.url);
		}
	}

	function stageLabel(status: DownloadJob['status']) {
		switch (status) {
			case 'queued':
				return 'Queued';
			case 'downloading':
				return 'Downloading';
			case 'importing':
				return 'Importing';
			case 'matching':
				return 'Matching';
			case 'completed':
				return 'Ready';
			case 'failed':
				return 'Failed';
		}
	}

	function stageClass(status: DownloadJob['status']) {
		if (['downloading', 'importing', 'matching'].includes(status)) return 'accent';
		if (status === 'completed') return 'ok';
		if (status === 'failed') return 'danger';
		return 'muted';
	}

	function isActiveJob(job: DownloadJob) {
		return ['queued', 'downloading', 'importing', 'matching'].includes(job.status);
	}

	function retryDownloaderReady(job: DownloadJob) {
		return job.downloader === 'spotdl' ? spotdlReady : ytdlpReady;
	}

	function idleSecs(job: DownloadJob) {
		return Math.max(0, Date.now() / 1000 - job.updatedAt);
	}

	function isStalled(job: DownloadJob) {
		return isActiveJob(job) && job.status !== 'queued' && idleSecs(job) > 120;
	}

	function matchBadge(job: DownloadJob) {
		if (job.matchStatus === 'matched') {
			const score = job.matchScore !== null ? ` ${Math.round(job.matchScore * 100)}%` : '';
			return {
				label: `Matched · ${providerLabel(job.matchProvider)}${score}`,
				cls: 'ok'
			};
		}
		if (job.matchStatus === 'needs_review' || job.matchStatus === 'unmatched') {
			return { label: 'Needs review', cls: 'warn' };
		}
		return null;
	}

	function retryFormat(job: DownloadJob) {
		return FORMATS.includes(job.audioFormat as DownloadFormat)
			? (job.audioFormat as DownloadFormat)
			: format;
	}

	async function retryJob(job: DownloadJob) {
		if (!writable) return;
		if (!retryDownloaderReady(job)) {
			toast.error(`${downloaderLabel(job.downloader)} is missing or disabled`);
			return;
		}
		try {
			await downloadsStore.retry(job, retryFormat(job), {
				autoMatch: settingsStore.value.autoMatchDownloads,
				writeFileTags: settingsStore.value.writeTagsToFiles && writable,
				organizeFile: settingsStore.value.organizeDownloads && writable
			});
			toast.success('Download retried');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not retry this download');
		}
	}

	async function dismissJob(job: DownloadJob) {
		if (await downloadsStore.dismiss(job.id)) toast.push('Download dismissed');
		else toast.error(downloadsStore.error || 'Could not dismiss this download');
	}

	async function clearFinished() {
		try {
			const count = await downloadsStore.clearFinished();
			if (count) toast.success(`Cleared ${count} finished download${count === 1 ? '' : 's'}`);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not clear finished downloads');
		}
	}

	async function clearFailed() {
		try {
			const count = await downloadsStore.clearFailed();
			if (count) toast.success(`Cleared ${count} failed download${count === 1 ? '' : 's'}`);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not clear failed downloads');
		}
	}

	function searchFailedJob(job: DownloadJob) {
		const terms = [job.sourceArtist, job.sourceTitle]
			.map((part) => (part || '').trim())
			.filter(Boolean)
			.join(' ');
		if (!terms) return;
		if (previewOpen) closePreview();
		discoverTab = 'search';
		mobileTab = 'search';
		searchType = 'tracks';
		source = 'all';
		query = terms;
		void submitSearch();
	}

	async function retryFailed() {
		if (retryingFailed) return;
		if (!writable) {
			toast.error('Library storage is read-only');
			return;
		}
		const failed = downloadsStore.jobs
			.filter((job) => job.status === 'failed' && retryDownloaderReady(job))
			.slice(0, 20);
		if (!failed.length) {
			toast.push('No failed downloads can be retried');
			return;
		}
		retryingFailed = true;
		try {
			const results = await Promise.allSettled(
				failed.map((job) =>
					downloadsStore.retry(job, retryFormat(job), {
						autoMatch: settingsStore.value.autoMatchDownloads,
						writeFileTags: settingsStore.value.writeTagsToFiles && writable,
						organizeFile: settingsStore.value.organizeDownloads && writable
					})
				)
			);
			const retried = results.filter((result) => result.status === 'fulfilled').length;
			const failedCount = results.length - retried;
			if (retried) {
				toast.success(`Retried ${retried} failed download${retried === 1 ? '' : 's'}`);
			}
			if (failedCount) {
				toast.error(`Could not retry ${failedCount} download${failedCount === 1 ? '' : 's'}`);
			}
		} finally {
			retryingFailed = false;
		}
	}

	async function cancelQueued() {
		if (cancellingQueued) return;
		cancellingQueued = true;
		try {
			const cancelled = await downloadsStore.cancelQueued();
			if (cancelled) {
				toast.success(`Cancelled ${cancelled} queued download${cancelled === 1 ? '' : 's'}`);
			} else {
				toast.push('No queued downloads to cancel');
			}
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not cancel queued downloads');
		} finally {
			cancellingQueued = false;
		}
	}

	async function trackForJob(job: DownloadJob): Promise<Track | null> {
		if (job.track) return job.track;
		if (job.trackId === null) return null;
		try {
			return await api.track(job.trackId);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not load the imported track');
			return null;
		}
	}

	async function playJob(job: DownloadJob) {
		const track = await trackForJob(job);
		if (track) await player.playTrack(track);
	}

	async function recognizeJob(job: DownloadJob) {
		const track = await trackForJob(job);
		if (track) ui.openRecognize(track);
	}

	async function editJob(job: DownloadJob) {
		const track = await trackForJob(job);
		if (track) ui.openEdit(track);
	}

	function jobThumbClass(job: DownloadJob) {
		if (job.source === 'youtube') return 'jobthumb youtube';
		if (job.source === 'soundcloud') return 'jobthumb soundcloud';
		return 'jobthumb spotify';
	}

	function selectDiscoverTab(tab: DiscoverTab) {
		discoverTab = tab;
		mobileTab = 'search';
		if (tab === 'spotify' && !spotifyHome && !spotifyHomeLoading) {
			void loadSpotifyHome(false);
		}
	}

	async function loadSpotifyHome(refresh = false) {
		if (spotifyHomeLoading) return;
		spotifyHomeLoading = true;
		spotifyHomeError = '';
		try {
			spotifyHome = await api.spotifyHome(refresh);
		} catch (caught) {
			spotifyHomeError =
				caught instanceof Error ? caught.message : 'Could not load your Spotify Home feed';
		} finally {
			spotifyHomeLoading = false;
		}
	}
</script>

<div class="discovermasthead">
	<div>
		<div class="eyebrow">ACQUIRE</div>
		<h1>Discover</h1>
		<p class="muted">
			Search YouTube, Spotify, and SoundCloud via Obscura and pull tracks straight into your
			library.
		</p>
	</div>
	<div class="toolstrip" aria-label="Server tool status">
		{#each toolItems as item (item.id)}
			<button
				class="toolpill {toolClass(item.probe)}"
				type="button"
				onclick={() => goto('/providers')}
				title={toolTooltip(item.probe, item.label)}
			>
				<span class="tooldot"></span>{item.label}
			</button>
		{/each}
	</div>
</div>

{#if toolsError}
	<div class="notice" role="alert" style="margin-bottom:12px">
		<AlertTriangle size={15} />
		<span>{toolsError}</span>
		<button class="textbtn" type="button" onclick={loadTools} style="margin-left:auto">
			<RefreshCw size={12} /> Retry
		</button>
	</div>
{:else if isWritableKnown && !writable}
	<div class="notice" role="alert" style="margin-bottom:12px">
		<AlertTriangle size={15} />
		<span>
			Library storage is read-only. Search and playlist previews work normally, but downloads
			are disabled until storage becomes writable.
		</span>
	</div>
{/if}

<div class="discover-top-tabs" role="tablist" aria-label="Discover mode">
	<button
		class="discover-toptab"
		class:active={discoverTab === 'search'}
		type="button"
		role="tab"
		aria-selected={discoverTab === 'search'}
		onclick={() => selectDiscoverTab('search')}
	>
		<Search size={14} /> Search & Links
	</button>
	<button
		class="discover-toptab spotify-tab"
		class:active={discoverTab === 'spotify'}
		type="button"
		role="tab"
		aria-selected={discoverTab === 'spotify'}
		onclick={() => selectDiscoverTab('spotify')}
	>
		<Sparkles size={14} /> Spotify For You
	</button>
</div>

{#if discoverTab === 'search'}
<div class="discover-searchbar">
	<div class="searchfield">
		<Search size={16} />
		<input
			data-search-input
			type="search"
			onpaste={pasteSearch}
			oninput={(event) => editSearch(event.currentTarget.value)}
			bind:value={query}
			onkeydown={(event) => {
				if (event.key === 'Enter' && !event.isComposing) void submitSearch();
			}}
			placeholder={searchType === 'playlists'
				? 'Search playlists or paste a track or playlist link...'
				: 'Search songs, artists, or albums, or paste a track link...'}
			aria-label={searchType === 'playlists'
				? 'Search YouTube, Spotify, and SoundCloud playlists'
				: 'Search YouTube, Spotify, and SoundCloud'}
		/>
		{#if query}
			<button class="searchclear" type="button" aria-label="Clear search" onclick={clearSearch}>
				<X size={14} />
			</button>
		{/if}
	</div>
	<button
		class="filled discover-searchbtn"
		type="button"
		onclick={submitSearch}
		disabled={searching || !canSubmitSearch}
		title={!canSubmitSearch ? 'Obscura is unavailable or disabled in Providers' : undefined}
	>
		{#if searching}<Loader2 size={14} class="spin" />{:else}<Search size={14} />{/if}
		{searching ? 'Searching…' : 'Search'}
	</button>
</div>

<div class="discover-filters">
	<div class="discover-filterchips">
		<div class="chips discover-modeseg" role="tablist" aria-label="Search result type">
			<button
				class="chip"
				class:active={searchType === 'tracks'}
				type="button"
				role="tab"
				aria-selected={searchType === 'tracks'}
				onclick={() => selectSearchType('tracks')}
			>
				Tracks
			</button>
			<button
				class="chip"
				class:active={searchType === 'playlists'}
				type="button"
				role="tab"
				aria-selected={searchType === 'playlists'}
				onclick={() => selectSearchType('playlists')}
			>
				Playlists
			</button>
		</div>
		<div class="chips" role="tablist" aria-label="Search sources">
			{#each SOURCE_OPTIONS as option (option.value)}
				<button
					class="chip"
					class:active={source === option.value}
					type="button"
					role="tab"
					aria-selected={source === option.value}
					onclick={() => (source = option.value)}
				>
					{option.label}
				</button>
			{/each}
		</div>
	</div>
	<label class="formatselect">
		<span class="muted">Format:</span>
		<select bind:value={format} aria-label="Target download audio format">
			{#each FORMATS as value (value)}
				<option value={value}>{formatLabel(value)}</option>
			{/each}
		</select>
	</label>
</div>

<form class="discover-playlistbar" onsubmit={previewPlaylistFromBar}>
	<div class="searchfield">
		<ListMusic size={16} />
		<input
			type="text"
			inputmode="url"
			bind:value={playlistUrl}
			placeholder="Paste a YouTube, Spotify, or SoundCloud playlist link"
			aria-label="YouTube, Spotify, or SoundCloud playlist link"
			autocomplete="off"
			spellcheck="false"
		/>
	</div>
	<button
		class="tonal discover-queuebtn"
		type="submit"
		disabled={previewLoading || !playlistUrl.trim()}
		title="Preview tracks before queueing"
	>
		{#if previewLoading}<Loader2 size={14} class="spin" />{:else}<ListMusic size={14} />{/if}
		{previewLoading ? 'Loading…' : 'Preview playlist'}
	</button>
	<p class="muted discover-playlisthint">
		YouTube and SoundCloud playlists expand up to 5,000 tracks via yt-dlp. Spotify shows the first 100 tracks
		unauthenticated, or up to 5,000 once Spotify cookies are synced in Settings.
	</p>
</form>
{/if}

<div class="discover-mobiletabs" role="tablist" aria-label="Discover panels">
	<button
		class="chip"
		class:active={mobileTab === 'search'}
		type="button"
		role="tab"
		aria-selected={mobileTab === 'search'}
		onclick={() => (mobileTab = 'search')}
	>
		Search
	</button>
	<button
		class="chip"
		class:active={mobileTab === 'downloads'}
		type="button"
		role="tab"
		aria-selected={mobileTab === 'downloads'}
		onclick={() => (mobileTab = 'downloads')}
	>
		Downloads ({activeDownloads})
	</button>
</div>

<div class="discover-layout">
	<section class="discover-main" class:mobilehidden={mobileTab === 'downloads'}>
		{#if previewOpen}
			<div class="playlistpreview">
				<div class="previewhead">
					<div class="previewart {preview?.playlist.source ?? 'youtube'}">
						{#if preview?.playlist.thumbnailUrl}
							<Cover src={preview.playlist.thumbnailUrl} alt="" cls="coverfill" />
						{:else}
							<span class="previewartglyph"><ListMusic size={22} /></span>
						{/if}
					</div>
					<div class="previewheadinfo">
						<span class="previewtitle">{preview?.playlist.name ?? 'Playlist preview'}</span>
						<div class="previewmeta">
							{#if preview}
								<span class="sourcebadge {preview.playlist.source}">
									{sourceLabel(preview.playlist.source)}
								</span>
								<span class="pill tabular">
									{preview.playlist.count} track{preview.playlist.count === 1 ? '' : 's'}
								</span>
								{#if preview.playlist.truncated}
									<span class="pill warn">
										Showing first {preview.tracks.length} of {preview.playlist.totalCount}
									</span>
								{/if}
								<a
									class="textbtn"
									href={preview.playlist.url}
									target="_blank"
									rel="noopener noreferrer"
								>
									<ExternalLink size={12} /> Open playlist
								</a>
							{:else}
								<span class="pill"><Loader2 size={11} class="spin" /> Loading playlist…</span>
							{/if}
						</div>
					</div>
					<button class="tonal previewback" type="button" onclick={closePreview}>
						<ChevronLeft size={14} /> Back to results
					</button>
				</div>

				{#if preview && preview.playlist.source === 'spotify' && preview.playlist.authenticated === false && preview.tracks.length >= 90}
					<div class="notice slim" role="status" style="margin-bottom:10px">
						<AlertTriangle size={14} />
						<span>Sync Spotify cookies in Settings to unlock full playlists beyond 100 tracks.</span>
						<a class="textbtn" href="/settings" style="margin-left:auto;white-space:nowrap">
							Open Settings
						</a>
					</div>
				{/if}

				{#if previewError}
					<div class="notice" role="alert">
						<AlertTriangle size={15} />
						<span>{previewError}</span>
						<button
							class="textbtn"
							type="button"
							style="margin-left:auto"
							onclick={() => void loadPlaylistPreview(previewUrl)}
						>
							<RefreshCw size={12} /> Retry
						</button>
					</div>
				{:else if previewLoading}
					<div class="loadingline">
						<Loader2 size={15} class="spin" /> Loading playlist tracks…
					</div>
				{:else if preview}
					<div class="previewtoolbar">
						<label class="previewmaster">
							<input
								bind:this={masterBox}
								type="checkbox"
								checked={allVisibleSelected}
								disabled={!selectableVisiblePreviewTracks.length}
								onchange={toggleAllVisiblePreviewTracks}
								aria-label="Select all visible tracks in this playlist"
							/>
							<span>Select all</span>
						</label>
						{#if selectedPreviewUrls.length}
							<button class="textbtn" type="button" onclick={clearPreviewSelection}>Clear</button>
						{/if}
						<span class="previewcount tabular">{selectedPreviewUrls.length} selected</span>
						<div class="searchfield previewfilter">
							<Search size={13} />
							<input
								type="search"
								bind:value={previewFilter}
								placeholder="Filter tracks in this playlist…"
								aria-label="Filter tracks in this playlist"
							/>
							{#if previewFilter}
								<button
									class="searchclear"
									type="button"
									aria-label="Clear playlist filter"
									onclick={() => (previewFilter = '')}
								>
									<X size={12} />
								</button>
							{/if}
						</div>
						<button
							class="filled previewqueuebtn"
							type="button"
							disabled={!canQueueTracks || !selectedPreviewTracks.length}
							onclick={queueSelectedPreviewTracks}
							title={!writable ? 'Library storage is read-only' : 'Queue the selected tracks'}
						>
							{#if queueingPreview}<Loader2 size={13} class="spin" />{:else}<Download size={13} />{/if}
							Queue selected ({selectedPreviewTracks.length})
						</button>
						<button
							class="tonal previewqueuebtn"
							type="button"
							disabled={!canQueueTracks || !unqueuedPreviewTracks.length}
							onclick={queueAllPreviewTracks}
							title={!writable ? 'Library storage is read-only' : 'Queue every unqueued track'}
						>
							<ListMusic size={13} /> Queue all ({unqueuedPreviewTracks.length})
						</button>
					</div>

					{#if !previewTracks.length}
						<div class="emptystate">
							<ListMusic size={22} />
							<strong>No tracks found in this playlist</strong>
							<span>The playlist may be private or empty.</span>
						</div>
					{:else if !visiblePreviewTracks.length}
						<div class="emptystate">
							<Search size={22} />
							<strong>No tracks match this filter</strong>
							<span>Clear the filter or try another word.</span>
						</div>
					{:else}
						<div class="previewlist" role="list">
							{#each visiblePreviewTracks as track, index (track.url)}
								{@const job = previewJobFor(track)}
								{@const alreadyInLibrary = isPreviewTrackInLibrary(track)}
								{@const activeJob = job && isActiveJob(job) ? job : null}
								{@const reason = previewTrackReason(track)}
								{@const busy = downloadingTracks.includes(track.url)}
								{@const previewing = previewingUrl === track.url}
								<div
									class="previewtrack"
									role="listitem"
									class:selected={!alreadyInLibrary && selectedPreviewUrls.includes(track.url)}
									class:previewing
								>
									<input
										type="checkbox"
										checked={!alreadyInLibrary && selectedPreviewUrls.includes(track.url)}
										disabled={alreadyInLibrary}
										onchange={() => togglePreviewTrack(track)}
										aria-label={`Select ${track.title}`}
									/>
									<span class="previewindex tabular">{index + 1}</span>
									<div class="previewthumb">
										<Cover src={track.thumbnailUrl} alt="" />
										{#if track.previewUrl}
											<button
												class="previewplaybtn"
												type="button"
												onclick={(event) => {
													event.stopPropagation();
													void togglePreviewPlayback(track);
												}}
												aria-label={previewing && previewPlaying
													? `Pause preview of ${track.title}`
													: `Play 30 second preview of ${track.title}`}
												title={previewing && previewPlaying ? 'Pause preview' : 'Play 30 second preview'}
											>
												{#if previewing && previewPlaying}
													<Pause size={13} />
												{:else}
													<Play size={13} />
												{/if}
											</button>
										{/if}
									</div>
									<div class="previewtrackinfo">
										<span class="previewtracktitle" title={track.title}>{track.title}</span>
										<span class="previewtrackartist">{track.artist || 'Unknown artist'}</span>
										{#if previewing}
											<span class="previewreadout tabular">
												Preview · {formatTime(previewCurrent)} / {formatTime(previewTotal)}
											</span>
										{/if}
									</div>
									<span class="previewduration tabular">
										{track.durationSecs ? formatTime(track.durationSecs) : '—'}
									</span>
									<div class="previewtrackactions">
										<a
											class="iconbtn"
											href={track.url}
											target="_blank"
											rel="noopener noreferrer"
											aria-label={`Open ${track.title} on ${sourceLabel(track.source)}`}
											title={`Open on ${sourceLabel(track.source)}`}
										>
											<ExternalLink size={13} />
										</a>
										{#if track.source === 'spotify' && !alreadyInLibrary}
											<button
												class="outlined previewfallback"
												type="button"
												onclick={() => downloadPreviewTrack(track, true)}
												disabled={busy || Boolean(activeJob) || Boolean(previewTrackReason(track, true))}
												aria-label={`Download ${track.title} via yt-dlp`}
												title={previewTrackReason(track, true) ||
													'Download via yt-dlp fallback if spotDL hits Spotify rate limits'}
											>
												<Download size={11} /> <span class="previewfallbacklabel">yt-dlp</span>
											</button>
										{/if}
										{#if alreadyInLibrary}
											<span class="pill">Already in library</span>
										{:else if activeJob}
											<button class="tonal queued" type="button" disabled>
												{activeJob.status === 'queued' ? 'Queued' : 'Downloading…'}
											</button>
										{:else}
											<button
												class="tonal previewdownload"
												type="button"
												onclick={() => downloadPreviewTrack(track)}
												disabled={busy || Boolean(reason)}
												title={reason || `Download via ${downloaderLabel(track.downloader)}`}
											>
												{#if busy}<Loader2 size={12} class="spin" />{:else}<Download size={12} />{/if}
												{busy ? 'Queueing…' : 'Download'}
											</button>
										{/if}
									</div>
									{#if previewing}
										<span class="previewprogress" aria-hidden="true">
											<span style="width:{Math.round(previewProgress * 100)}%"></span>
										</span>
									{/if}
								</div>
							{/each}
						</div>
					{/if}
				{/if}
			</div>
		{:else if discoverTab === 'spotify'}
			<div class="sp-home">
				<div class="sp-home-head">
					<div>
						<span class="sp-eyebrow">SPOTIFY HOME</span>
						<h2>
							{spotifyHome?.profileName ? `Made for ${spotifyHome.profileName}` : 'Daily Mixes & Recommended Radio'}
						</h2>
						<p class="muted">
							Pulled from your Spotify profile via Obscura. Click any mix or radio to preview tracks and download missing songs.
						</p>
					</div>
					<div class="sp-home-actions">
						<button
							class="outlined"
							type="button"
							onclick={() => loadSpotifyHome(true)}
							disabled={spotifyHomeLoading}
						>
							<RefreshCw size={13} class={spotifyHomeLoading ? 'spin' : ''} />
							{spotifyHomeLoading ? 'Loading…' : 'Refresh'}
						</button>
					</div>
				</div>

				{#if spotifyHomeLoading && !spotifyHome}
					<div class="emptystate sp-loading">
						<Loader2 size={24} class="spin" />
						<strong>Loading your Spotify Home…</strong>
						<span>Fetching your Daily Mixes, Discover Weekly, and Recommended Radio using your synced Spotify cookies.</span>
					</div>
				{:else if spotifyHomeError}
					<div class="notice" role="alert">
						<AlertTriangle size={15} />
						<span>{spotifyHomeError}</span>
						<button class="textbtn" type="button" onclick={() => loadSpotifyHome(true)} style="margin-left:auto">
							<RefreshCw size={12} /> Retry
						</button>
					</div>
				{:else if spotifyHome && !spotifyHome.configured}
					<div class="emptystate">
						<Sparkles size={24} />
						<strong>Connect your Spotify cookies</strong>
						<span>
							Upload your Spotify browser cookies in Settings so Hitori can load your personalized Daily Mixes, Discover Weekly, and Recommended Radio playlists.
						</span>
						<button class="filled" type="button" onclick={() => goto('/settings?tab=general')}>
							Open Spotify Cookie Settings
						</button>
					</div>
				{:else if spotifyHome && (spotifyHome.shortcuts.length || spotifyHome.sections.length)}
					{#if !spotifyHome.authenticated}
						<div class="notice slim" style="margin-bottom:14px">
							<AlertTriangle size={14} />
							<span>
								Spotify cookies appear expired or signed out — showing public playlists. Re-sync your Spotify cookies in
								<a href="/settings?tab=general">Settings</a> for personalized Daily Mixes.
							</span>
						</div>
					{/if}

					{#if spotifyHome.shortcuts.length}
						<div class="sp-shortcuts">
							{#each spotifyHome.shortcuts as item (item.id)}
								<button
									class="sp-shortcut"
									type="button"
									onclick={() => loadPlaylistPreview(item.url)}
								>
									<div class="sp-shortcut-art">
										{#if item.thumbnailUrl}
											<Cover src={item.thumbnailUrl} alt="" cls="coverfill" />
										{:else}
											<ListMusic size={20} />
										{/if}
									</div>
									<span class="sp-shortcut-title">{item.title}</span>
									<span class="sp-shortcut-play" aria-hidden="true"><Download size={14} /></span>
								</button>
							{/each}
						</div>
					{/if}

					{#each spotifyHome.sections as section (section.title)}
						<div class="sp-shelf">
							<div class="sp-shelf-head">
								<h3>{section.title}</h3>
								<span class="muted">{section.items.length} playlists</span>
							</div>
							<div class="sp-row">
								{#each section.items as card (card.id)}
									<button
										class="sp-card"
										type="button"
										onclick={() => loadPlaylistPreview(card.url)}
									>
										<div class="sp-card-art">
											{#if card.thumbnailUrl}
												<Cover src={card.thumbnailUrl} alt={card.title} cls="coverfill" />
											{:else}
												<div class="sp-card-fallback"><ListMusic size={28} /></div>
											{/if}
											<span class="sp-card-fab" aria-hidden="true">
												<Download size={15} />
											</span>
										</div>
										<strong class="sp-card-title">{card.title}</strong>
										{#if card.subtitle}
											<small class="sp-card-sub muted">{card.subtitle}</small>
										{/if}
									</button>
								{/each}
							</div>
						</div>
					{/each}
				{:else}
					<div class="emptystate">
						<Compass size={24} />
						<strong>No Spotify playlists found yet</strong>
						<span>Try refreshing, or verify your Spotify cookies in Settings.</span>
						<button class="tonal" type="button" onclick={() => loadSpotifyHome(true)}>
							<RefreshCw size={13} /> Refresh Spotify Home
						</button>
					</div>
				{/if}
			</div>
		{:else}
		{#if warnings.length && !warningsDismissed}
			<div class="notice slim" style="margin-bottom:12px">
				<AlertTriangle size={14} />
				<span>{warnings.join(' · ')}</span>
				<button
					class="iconbtn"
					type="button"
					aria-label="Dismiss search warnings"
					onclick={() => (warningsDismissed = true)}
				>
					<X size={13} />
				</button>
			</div>
		{/if}
		{#if searchError}
			<div class="notice" role="alert" style="margin-bottom:12px">
				<AlertTriangle size={15} />
				<span>{searchError}</span>
				{#if trackLookup && trackLinkSource(query.trim(), true)}
					<button class="textbtn" type="button" onclick={submitSearch}>Retry</button>
				{/if}
			</div>
		{/if}

		{#if searching}
			<div class="discover-helper" role="status">
				<Loader2 size={13} class="spin" />
				{#if trackLookup}
					Finding track on {sourceLabel(trackLookup)}…
				{:else if searchingSources.includes('spotify') || searchingSources.includes('soundcloud')}
					Querying Obscura headless browser — Spotify and SoundCloud results can take a few seconds…
				{:else}
					Querying Obscura headless browser…
				{/if}
			</div>
			<div class="searchresults">
				{#each (trackLookup ? [0] : [0, 1, 2, 3]) as index (index)}
					<div class="searchresult skeleton">
						<div class="resultskeletonthumb"></div>
						<div class="resultskeletonlines"><span></span><span></span><span></span></div>
					</div>
				{/each}
			</div>
		{:else if filteredResults.length}
			<div class="resultsheading">
				<h2>{trackLookup ? 'Track from link' : 'Results'}</h2>
				<span class="muted">
					{filteredResults.length} {resultNoun}{filteredResults.length === 1 ? '' : 's'}
				</span>
			</div>
			<div class="searchresults">
				{#each filteredResults as result (resultKey(result))}
					{@const activeJob = activeJobFor(result)}
					{@const busy = downloading.some((item) => item === resultKey(result) || item === `${resultKey(result)}:fallback`)}
					{@const primaryDownloader = toolForResult(result)}
					{@const primaryReason = disabledReason(result)}
					{@const fallbackReason = disabledReason(result, true)}
					{#if result.kind === 'playlist'}
						<article class="searchresult playlistresult">
							<div class="resultthumb playlist {result.source}">
								<Cover src={result.thumbnailUrl} alt="" cls="coverfill" />
								<span class="playlistglyph"><ListMusic size={15} /></span>
							</div>
							<div class="resultmeta">
								<div class="resulttitle">
									<span>{result.title}</span>
								</div>
								<div class="resultartist">
									<span>{result.artist || 'Unknown creator'}</span>
								</div>
								<div class="resultpills">
									<span class="sourcebadge {result.source}">{sourceLabel(result.source)}</span>
									<span class="pill">Playlist</span>
									{#if result.trackCount}
										<span class="pill tabular">{result.trackCount} tracks</span>
									{/if}
									{#if result.published}
										<span class="muted resultpublished">{result.published}</span>
									{/if}
								</div>
							</div>
							<div class="resultactions">
								<a
									class="iconbtn"
									href={result.url}
									target="_blank"
									rel="noopener noreferrer"
									aria-label={`Open on ${sourceLabel(result.source)}`}
									title={`Open on ${sourceLabel(result.source)}`}
								>
									<ExternalLink size={15} />
								</a>
								<button
									class="filled resultpreview"
									type="button"
									onclick={() => loadPlaylistPreview(result.url)}
									disabled={previewLoading}
								>
									{#if previewLoading}<Loader2 size={13} class="spin" />{:else}<ListMusic size={13} />{/if}
									Preview tracks
								</button>
							</div>
						</article>
					{:else}
					<article class="searchresult">
						<div class="resultthumb {result.source}">
							<Cover src={result.thumbnailUrl} alt="" cls="coverfill" />
						</div>
						<div class="resultmeta">
							<div class="resulttitle">
								<span>{result.title}</span>
								{#if result.explicit}<span class="explicitbadge" title="Explicit">E</span>{/if}
							</div>
							<div class="resultartist">
								<span>{result.artist || 'Unknown artist'}</span>
								{#if result.album}<span class="dot">·</span><span class="muted">{result.album}</span>{/if}
							</div>
							<div class="resultpills">
								<span class="sourcebadge {result.source}">{sourceLabel(result.source)}</span>
								{#if result.durationSecs}
									<span class="pill tabular">{formatTime(result.durationSecs)}</span>
								{/if}
								{#if result.published}<span class="muted resultpublished">{result.published}</span>{/if}
							</div>
						</div>
						<div class="resultactions">
							<a
								class="iconbtn"
								href={result.url}
								target="_blank"
								rel="noopener noreferrer"
								aria-label={`Open on ${sourceLabel(result.source)}`}
								title={`Open on ${sourceLabel(result.source)}`}
							>
								<ExternalLink size={15} />
							</a>
							{#if result.source === 'spotify'}
								<button
									class="outlined resultfallback"
									type="button"
									onclick={() => queueDownload(result, true)}
									disabled={busy || Boolean(activeJob) || Boolean(fallbackReason)}
									title={fallbackReason || 'Download via yt-dlp fallback if spotDL hits Spotify rate limits'}
								>
									{#if busy}<Loader2 size={12} class="spin" />{:else}<Download size={12} />{/if}
									yt-dlp
								</button>
							{/if}
							{#if activeJob}
								<button class="tonal queued" type="button" disabled>
									{activeJob.status === 'queued' ? 'Queued' : 'Downloading…'}
								</button>
							{:else}
								<button
									class="tonal resultdownload"
									type="button"
									onclick={() => queueDownload(result)}
									disabled={busy || Boolean(primaryReason)}
									title={primaryReason || `Download via ${downloaderLabel(primaryDownloader)}`}
								>
									{#if busy}<Loader2 size={13} class="spin" />{:else}<Download size={13} />{/if}
									{busy ? 'Queueing…' : 'Download'}
								</button>
							{/if}
						</div>
					</article>
					{/if}
				{/each}
			</div>
		{:else if searched && !searchError && results.length}
			<div class="emptystate">
				<Compass size={24} />
				<strong>No matching {resultNoun}s in this source</strong>
				<span>Try “All” or another source filter.</span>
			</div>
		{:else if searched && !searchError}
			<div class="emptystate">
				<Compass size={24} />
				<strong>No matching {resultNoun}s found</strong>
				<span>{trackLookup ? 'Check that the link opens a track and try again.' : 'Simplify the query or switch source filter chips.'}</span>
			</div>
		{:else}
			<div class="emptystate discover-empty">
				<Compass size={26} />
				<strong>
					{searchType === 'playlists'
						? 'Search YouTube, Spotify, or SoundCloud playlists'
						: 'Search YouTube, Spotify, or SoundCloud'}
				</strong>
				<span>
					{searchType === 'playlists'
						? 'Preview a playlist and download only the tracks you want — or paste a playlist link above.'
						: 'Find tracks to download into Hitori — Obscura handles the headless browser search.'}
				</span>
			</div>
		{/if}
		{/if}
	</section>

	<aside class="discover-downloads" class:mobilehidden={mobileTab === 'search'} aria-label="Downloads">
		<section class="panel downloads-panel">
			<div class="downloads-head">
				<div>
					<div class="downloadsheading">
						<h2>Downloads</h2>
						{#if activeDownloads > 0}
							<span class="badge accent tabular">
								<span class="downloaddot"></span>{activeDownloads} active{queuedDownloads > 0
									? ` · ${queuedDownloads} queued`
									: ''}
							</span>
						{/if}
					</div>
					<small class="muted">
						{activeDownloads > 0
							? 'Live queue and recent history'
							: downloadsStore.finishedCount > 0
								? 'Recent history'
								: 'Queue is empty'}
					</small>
				</div>
				<div class="downloads-head-actions">
					{#if failedDownloads > 0}
						<button
							class="textbtn"
							type="button"
							onclick={retryFailed}
							disabled={retryingFailed || !writable}
							title={!writable
								? 'Library storage is read-only'
								: 'Retry failed downloads in the loaded queue (up to 20)'}
						>
							{#if retryingFailed}
								<Loader2 size={12} class="spin" />
							{:else}
								<RefreshCw size={12} />
							{/if}
							Retry failed ({failedDownloads})
						</button>
						<button
							class="textbtn"
							type="button"
							onclick={clearFailed}
							title="Remove all failed downloads from the queue"
						>
							Clear failed
						</button>
					{/if}
					{#if queuedDownloads > 0}
						<button
							class="textbtn"
							type="button"
							onclick={cancelQueued}
							disabled={cancellingQueued}
							title="Cancel every queued download"
						>
							{#if cancellingQueued}<Loader2 size={12} class="spin" />{/if}
							Cancel queued ({queuedDownloads})
						</button>
					{/if}
					{#if downloadsStore.completedJobs.length}
						<button class="textbtn" type="button" onclick={clearFinished}>Clear finished</button>
					{/if}
				</div>
			</div>

			{#if downloadsStore.error}
				<div class="notice" style="margin-bottom:10px">
					<AlertTriangle size={14} />
					<span>{downloadsStore.error}</span>
					<button class="textbtn" type="button" onclick={() => downloadsStore.refresh(true)}>
						<RefreshCw size={12} /> Retry
					</button>
				</div>
			{/if}

			{#if downloadsStore.loading && !downloadsStore.jobs.length}
				<div class="loadingline"><Loader2 size={14} class="spin" /> Loading downloads…</div>
			{:else if !downloadsStore.jobs.length}
				<div class="downloads-empty">
					<Download size={22} />
					<strong>No downloads yet</strong>
					<span>Pick a search result to start a server-side download.</span>
				</div>
			{:else}
				<div class="downloadjobs">
					{#each downloadsStore.jobs as job (job.id)}
						{@const active = isActiveJob(job)}
						{@const match = matchBadge(job)}
						<article class="downloadjob" class:active>
							<div class="jobtop">
								<div class={jobThumbClass(job)}>
									<Cover src={job.thumbnailUrl} alt="" cls="coverfill" />
								</div>
								<div class="jobtitle">
									<strong>{job.sourceTitle}</strong>
									<small>{job.sourceArtist || sourceLabel(job.source)}</small>
								</div>
								{#if !active || job.status === 'queued'}
									<button
										class="iconbtn"
										type="button"
										onclick={() => dismissJob(job)}
										aria-label={job.status === 'queued' ? 'Cancel queued download' : `Dismiss ${job.sourceTitle}`}
										title={job.status === 'queued' ? 'Cancel queued download' : 'Dismiss'}
									>
										<X size={14} />
									</button>
								{/if}
							</div>
							<div class="jobpills">
								<span class="badge">{downloaderLabel(job.downloader)}</span>
								<span class="pill">{formatLabel(job.audioFormat)}</span>
								<span class="stagepill {stageClass(job.status)}">
									{#if active && job.status !== 'queued'}<span class="stagedot"></span>{/if}
									{stageLabel(job.status)}
								</span>
								{#if job.status === 'completed' && match}
									<span class="badge {match.cls}">{match.label}</span>
								{/if}
							</div>
							{#if active}
								{#if job.status !== 'queued'}
									<div class="jobprogress"><span></span></div>
								{/if}
								{#if job.stageMessage}<small class="jobstage">{job.stageMessage}</small>{/if}
								<small class="jobupdated">Updated {timeAgo(job.updatedAt)}</small>
								{#if isStalled(job)}
									<p class="jobstale" role="status">
										<AlertTriangle size={12} />
										<span>
											No progress for {Math.floor(idleSecs(job) / 60)}m — check the server log /
											cancel and retry.
										</span>
									</p>
								{/if}
							{/if}
							{#if job.status === 'failed'}
								<p class="joberror">{job.error || 'Download failed'}</p>
								<div class="jobactions">
									<button
										class="outlined"
										type="button"
										onclick={() => retryJob(job)}
										disabled={retryingFailed || !writable || !retryDownloaderReady(job)}
										title={
											!writable
												? 'Library storage is read-only'
												: !(job.downloader === 'spotdl' ? spotdlReady : ytdlpReady)
													? `${downloaderLabel(job.downloader)} is missing or disabled`
													: 'Retry download'
										}
									>
										<RefreshCw size={12} /> Retry
									</button>
									<button
										class="outlined"
										type="button"
										onclick={() => searchFailedJob(job)}
										disabled={!canSearch}
										title="Search manually for an alternative download"
									>
										<Search size={12} /> Search
									</button>
								</div>
							{/if}
							{#if job.status === 'completed'}
								<div class="jobactions">
									<button
										class="tonal"
										type="button"
										onclick={() => playJob(job)}
										disabled={job.trackId === null}
										title={job.trackId === null ? 'Track is no longer in the library' : undefined}
									>
										<Play size={12} /> Play
									</button>
									<button
										class="outlined"
										type="button"
										onclick={() => recognizeJob(job)}
										disabled={job.trackId === null}
										title={job.trackId === null ? 'Track is no longer in the library' : undefined}
									>
										<Sparkles size={12} /> Recognize / Match…
									</button>
									<button
										class="outlined"
										type="button"
										onclick={() => editJob(job)}
										disabled={job.trackId === null}
										title={job.trackId === null ? 'Track is no longer in the library' : undefined}
									>
										<Pencil size={12} /> Edit
									</button>
									<button class="textbtn" type="button" onclick={() => dismissJob(job)}>
										Dismiss
									</button>
								</div>
							{/if}
						</article>
					{/each}
				</div>
			{/if}
		</section>
	</aside>
</div>

<style>
	.discover-playlistbar {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px 10px;
		margin: 0 0 16px;
	}

	.discover-playlistbar .searchfield {
		flex: 1;
		min-width: 220px;
	}

	.discover-playlistbar .searchfield input {
		min-height: 38px;
	}

	.discover-queuebtn {
		flex: none;
		min-height: 38px;
		padding: 9px 16px;
		border-radius: 10px;
	}

	.discover-playlisthint {
		flex-basis: 100%;
		margin: 0;
		font-size: 10px;
		line-height: 1.4;
	}

	.downloads-head-actions {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		flex-wrap: wrap;
		gap: 4px;
	}

	.joberror {
		white-space: pre-wrap;
	}

	.jobupdated {
		display: block;
		margin-top: 4px;
		font-size: 9.5px;
		color: var(--muted);
	}

	.jobstale {
		display: flex;
		align-items: flex-start;
		gap: 5px;
		margin: 6px 0 0;
		padding: 6px 8px;
		border-radius: 8px;
		background: color-mix(in srgb, var(--warn) 12%, transparent);
		border: 1px solid color-mix(in srgb, var(--warn) 28%, transparent);
		color: var(--warn);
		font-size: 10px;
		line-height: 1.4;
	}

	.resultthumb.soundcloud {
		width: 64px;
		height: 64px;
		aspect-ratio: 1 / 1;
	}

	.jobthumb.soundcloud {
		width: 44px;
		height: 44px;
		aspect-ratio: 1 / 1;
	}

	.sourcebadge.soundcloud {
		color: #ff9a62;
		background: rgb(255 85 0 / 0.12);
		border: 1px solid rgb(255 85 0 / 0.32);
	}

	:global([data-theme='light']) .sourcebadge.soundcloud {
		color: #a83c00;
		background: rgb(168 60 0 / 0.08);
		border-color: rgb(168 60 0 / 0.26);
	}

	/* Discover top mode tabs & Spotify Home view */
	.discover-top-tabs {
		display: flex;
		gap: 8px;
		margin-bottom: 14px;
		border-bottom: 1px solid var(--line);
		padding-bottom: 10px;
	}
	.discover-toptab {
		display: inline-flex;
		align-items: center;
		gap: 7px;
		padding: 8px 14px;
		border-radius: 999px;
		font-size: 13px;
		font-weight: 600;
		color: var(--muted);
		background: var(--surface);
		border: 1px solid var(--line);
	}
	.discover-toptab:hover {
		color: var(--text);
		border-color: var(--line-strong);
	}
	.discover-toptab.active {
		color: var(--on-accent);
		background: var(--accent);
		border-color: var(--accent);
	}
	.discover-toptab.spotify-tab.active {
		background: #1db954;
		border-color: #1db954;
		color: #09170d;
	}

	.sp-home {
		display: flex;
		flex-direction: column;
		gap: 20px;
	}
	.sp-home-head {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: 14px;
		flex-wrap: wrap;
		padding: 18px 20px;
		border-radius: 16px;
		border: 1px solid color-mix(in srgb, #1db954 35%, var(--line));
		background: linear-gradient(
			135deg,
			color-mix(in srgb, #1db954 18%, var(--surface)) 0%,
			var(--surface) 70%
		);
	}
	.sp-eyebrow {
		display: inline-block;
		font-size: 10.5px;
		font-weight: 800;
		letter-spacing: 0.1em;
		color: #1db954;
		margin-bottom: 4px;
	}
	.sp-home-head h2 {
		margin: 0 0 4px;
		font-size: 1.35rem;
	}
	.sp-home-head p {
		margin: 0;
		font-size: 12.5px;
		max-width: 60ch;
	}
	.sp-shortcuts {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
		gap: 10px;
	}
	.sp-shortcut {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 0 12px 0 0;
		border-radius: 8px;
		overflow: hidden;
		background: var(--surface-high);
		border: 1px solid var(--line);
		text-align: left;
		transition: background-color 0.15s ease, border-color 0.15s ease;
	}
	.sp-shortcut:hover {
		background: var(--surface-highest);
		border-color: color-mix(in srgb, #1db954 45%, var(--line));
	}
	.sp-shortcut-art {
		width: 56px;
		height: 56px;
		flex-shrink: 0;
		background: var(--surface);
		display: grid;
		place-items: center;
		color: var(--muted);
	}
	.sp-shortcut-title {
		flex: 1;
		min-width: 0;
		font-weight: 700;
		font-size: 13px;
		overflow: hidden;
		text-overflow: ellipsis;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		-webkit-box-orient: vertical;
	}
	.sp-shortcut-play {
		width: 32px;
		height: 32px;
		border-radius: 999px;
		background: #1db954;
		color: #09170d;
		display: grid;
		place-items: center;
		opacity: 0;
		transform: translateY(2px);
		transition: opacity 0.15s ease, transform 0.15s ease;
		flex-shrink: 0;
	}
	.sp-shortcut:hover .sp-shortcut-play {
		opacity: 1;
		transform: translateY(0);
	}

	.sp-shelf {
		display: flex;
		flex-direction: column;
		gap: 10px;
	}
	.sp-shelf-head {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 10px;
	}
	.sp-shelf-head h3 {
		margin: 0;
		font-size: 1.15rem;
	}
	.sp-shelf-head span {
		font-size: 11.5px;
	}
	.sp-row {
		display: flex;
		gap: 14px;
		overflow-x: auto;
		padding: 4px 2px 10px;
		scroll-snap-type: x proximity;
		scrollbar-width: thin;
	}
	.sp-card {
		flex: 0 0 172px;
		scroll-snap-align: start;
		display: flex;
		flex-direction: column;
		gap: 8px;
		padding: 10px;
		border-radius: 12px;
		background: var(--surface);
		border: 1px solid var(--line);
		text-align: left;
		transition: background-color 0.15s ease, transform 0.15s ease, border-color 0.15s ease;
	}
	.sp-card:hover {
		background: var(--surface-high);
		border-color: color-mix(in srgb, #1db954 45%, var(--line));
		transform: translateY(-2px);
	}
	.sp-card-art {
		position: relative;
		width: 100%;
		aspect-ratio: 1 / 1;
		border-radius: 8px;
		overflow: hidden;
		background: var(--surface-high);
	}
	.sp-card-fallback {
		width: 100%;
		height: 100%;
		display: grid;
		place-items: center;
		color: var(--muted);
	}
	.sp-card-fab {
		position: absolute;
		right: 8px;
		bottom: 8px;
		width: 38px;
		height: 38px;
		border-radius: 999px;
		background: #1db954;
		color: #09170d;
		display: grid;
		place-items: center;
		box-shadow: 0 6px 16px rgb(0 0 0 / 0.45);
		opacity: 0;
		transform: translateY(6px);
		transition: opacity 0.16s ease, transform 0.16s ease;
	}
	.sp-card:hover .sp-card-fab {
		opacity: 1;
		transform: translateY(0);
	}
	.sp-card-title {
		font-size: 13px;
		line-height: 1.3;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.sp-card-sub {
		font-size: 11px;
		line-height: 1.35;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}
</style>
