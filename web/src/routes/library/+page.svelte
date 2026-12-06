<script lang="ts">
	import { onMount } from 'svelte';
	import { replaceState } from '$app/navigation';
	import { page } from '$app/stores';
	import {
		ArrowDown,
		ArrowUp,
		ChevronLeft,
		ChevronRight,
		Disc3,
		Folder as FolderIcon,
		FolderTree,
		Home,
		LayoutGrid,
		Layers,
		List,
		ListPlus,
		Loader2,
		MoreVertical,
		Play,
		RefreshCw,
		Search,
		Shuffle,
		Sparkles,
		Tag,
		Trash2,
		Users,
		X
	} from 'lucide-svelte';
	import {
		api,
		type Album,
		type Artist,
		type AutoRecognitionStatus,
		type Folder,
		type Track
	} from '$lib/stores/api';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatCount, formatTime } from '$lib/format';
	import Cover from '$lib/components/Cover.svelte';
	import TrackTable from '$lib/components/TrackTable.svelte';
	import DuplicatesModal from '$lib/components/DuplicatesModal.svelte';

	type Tab = 'tracks' | 'albums' | 'artists' | 'folders';

	const TAB_STORAGE_KEY = 'hitori.library.tab';

	function isValidTab(value: unknown): value is Tab {
		return value === 'tracks' || value === 'albums' || value === 'artists' || value === 'folders';
	}

	function readStoredTab(): Tab {
		try {
			const raw = localStorage.getItem(TAB_STORAGE_KEY);
			return isValidTab(raw) ? raw : 'tracks';
		} catch {
			return 'tracks';
		}
	}

	function saveTab(target: Tab) {
		try {
			localStorage.setItem(TAB_STORAGE_KEY, target);
		} catch {
			/* storage may be unavailable; tab state still works in memory */
		}
	}

	function resolveTabFromSearch(search: string): Tab {
		const params = new URLSearchParams(search);
		if (params.get('album')) return 'albums';
		if (params.get('artist')) return 'artists';
		const requested = params.get('tab');
		return isValidTab(requested) ? requested : readStoredTab();
	}

	const bootSearch = typeof location !== 'undefined' ? location.search : '';
	const initialTab = resolveTabFromSearch(bootSearch);

	let tab = $state<Tab>(initialTab);
	let tracks = $state<Track[]>([]);
	let trackTotal = $state(0);
	const TRACK_PAGE_SIZE = 500;
	let trackLimit = $state(TRACK_PAGE_SIZE);
	let nextTrackOffset = $state(0);
	let loadingMoreTracks = $state(false);
	let trackPageError = $state('');
	let trackQueryKey = '';
	let albums = $state<Album[]>([]);
	let artists = $state<Artist[]>([]);
	let folders = $state<Folder[]>([]);
	let folderTracks = $state<Track[]>([]);
	let loading = $state(true);
	let detailLoading = $state(false);
	let error = $state('');

	let q = $state('');
	let genre = $state('');
	let format = $state('');
	let tag = $state('');
	let sortKey = $state('title');
	let sortDir = $state<'asc' | 'desc'>('asc');
	let view = $state<'grid' | 'list'>(
		initialTab === 'tracks' ? 'list' : appearanceStore.value.defaultView
	);
	let cardSize = $state(170);

	let selectedAlbum = $state<{ album: string; albumArtist: string } | null>(null);
	let albumTracks = $state<Track[]>([]);
	let selectedArtist = $state<string | null>(null);
	let artistTracks = $state<Track[]>([]);
	let currentFolder = $state<string | null>('');

	let selectedIds = $state<number[]>([]);
	let duplicatesOpen = $state(false);
	let autoRunning = $state(false);
	let autoStatus = $state<AutoRecognitionStatus | null>(null);
	let autoPoll: ReturnType<typeof setInterval> | null = null;

	let searchTimer: ReturnType<typeof setTimeout> | null = null;
	let refreshToken = 0;
	let refreshAbort: AbortController | null = null;
	let detailToken = 0;
	let detailAbort: AbortController | null = null;

	const trackSortOptions = [
		{ value: 'title', label: 'Title' },
		{ value: 'artist', label: 'Artist' },
		{ value: 'album', label: 'Album' },
		{ value: 'added', label: 'Date added' },
		{ value: 'plays', label: 'Most played' },
		{ value: 'duration', label: 'Duration' },
		{ value: 'year', label: 'Year' }
	];
	const albumSortOptions = [
		{ value: 'title', label: 'Album title' },
		{ value: 'artist', label: 'Artist' },
		{ value: 'year', label: 'Year' },
		{ value: 'added', label: 'Recently added' },
		{ value: 'plays', label: 'Most played' },
		{ value: 'tracks', label: 'Track count' }
	];
	const artistSortOptions = [
		{ value: 'name', label: 'Artist name' },
		{ value: 'tracks', label: 'Track count' },
		{ value: 'albums', label: 'Album count' },
		{ value: 'plays', label: 'Most played' }
	];

	const sortOptions = $derived(
		tab === 'albums' ? albumSortOptions : tab === 'artists' ? artistSortOptions : trackSortOptions
	);

	const SORT_STORAGE_PREFIX = 'hitori.library.sort.';

	function sortOptionsFor(target: Tab) {
		return target === 'albums' ? albumSortOptions : target === 'artists' ? artistSortOptions : trackSortOptions;
	}

	function defaultSort(target: Tab): { key: string; dir: 'asc' | 'desc' } {
		return {
			key: target === 'albums' ? 'title' : target === 'artists' ? 'name' : 'title',
			dir: 'asc'
		};
	}

	function readStoredSort(target: Tab): { key: string; dir: 'asc' | 'desc' } | null {
		try {
			const raw = localStorage.getItem(SORT_STORAGE_PREFIX + target);
			if (!raw) return null;
			const parsed = JSON.parse(raw) as { key?: unknown; dir?: unknown };
			const key = parsed?.key;
			const dir = parsed?.dir;
			if (typeof key !== 'string' || (dir !== 'asc' && dir !== 'desc')) return null;
			if (!sortOptionsFor(target).some((option) => option.value === key)) return null;
			return { key, dir };
		} catch {
			return null;
		}
	}

	/** Restore the tab's saved sort, falling back to that tab's defaults. */
	function applyStoredSort(target: Tab) {
		const next = readStoredSort(target) ?? defaultSort(target);
		sortKey = next.key;
		sortDir = next.dir;
	}

	function saveSort() {
		try {
			localStorage.setItem(SORT_STORAGE_PREFIX + tab, JSON.stringify({ key: sortKey, dir: sortDir }));
		} catch {
			/* storage may be unavailable; sorting still works for this session */
		}
	}

	const counts = $derived({
		tracks: libraryStore.status?.tracks ?? trackTotal,
		albums: libraryStore.status?.albums ?? albums.length,
		artists: libraryStore.status?.artists ?? artists.length,
		folders: folders.length
	});

	const breadcrumbParts = $derived.by(() => {
		const path = currentFolder ?? '';
		if (!path) return [] as { name: string; path: string }[];
		const parts = path.split('/');
		return parts.map((name, index) => ({ name, path: parts.slice(0, index + 1).join('/') }));
	});

	const childFolders = $derived.by(() => {
		const root = currentFolder ?? '';
		const prefix = root ? `${root}/` : '';
		const map = new Map<string, { path: string; name: string; trackCount: number; durationSecs: number }>();
		for (const folder of folders) {
			if (folder.path === root) continue;
			if (prefix && !folder.path.startsWith(prefix)) continue;
			const relative = prefix ? folder.path.slice(prefix.length) : folder.path;
			if (!relative) continue;
			const first = relative.split('/')[0];
			const path = prefix ? `${prefix}${first}` : first;
			const entry = map.get(path) ?? { path, name: first, trackCount: 0, durationSecs: 0 };
			entry.trackCount += folder.trackCount;
			entry.durationSecs += folder.durationSecs;
			map.set(path, entry);
		}
		return [...map.values()].sort((a, b) => a.name.localeCompare(b.name));
	});

	const artistAlbums = $derived(
		selectedArtist ? albums.filter((album) => album.albumArtist === selectedArtist) : []
	);

	const albumDiscs = $derived.by(() => {
		const map = new Map<number, Track[]>();
		for (const track of albumTracks) {
			const disc = track.discNo ?? 1;
			const list = map.get(disc) ?? [];
			list.push(track);
			map.set(disc, list);
		}
		return [...map.entries()].sort((a, b) => a[0] - b[0]);
	});

	const albumFormats = $derived([...new Set(albumTracks.map((track) => track.format.toUpperCase()))]);

	const showToolbar = $derived(!selectedAlbum && !selectedArtist);
	const unmatched = $derived(libraryStore.status?.unmatchedTracks ?? 0);
	const autoProgress = $derived(
		autoStatus && autoStatus.total > 0 ? Math.round((autoStatus.processed / autoStatus.total) * 100) : 0
	);

	let lastDataVersion = ui.dataVersion;
	let mounted = $state(false);
	let lastAppliedSearch = '';
	let prevPageSearch = '';

	function abortRefresh() {
		if (refreshAbort) {
			refreshAbort.abort();
			refreshAbort = null;
		}
	}

	function abortDetail() {
		if (detailAbort) {
			detailAbort.abort();
			detailAbort = null;
		}
	}

	function isAbortError(caught: unknown, controller: AbortController): boolean {
		return (
			controller.signal.aborted ||
			(caught instanceof DOMException && caught.name === 'AbortError') ||
			(caught instanceof Error && caught.name === 'AbortError')
		);
	}

	onMount(() => {
		initialise();
		void restoreRecognition();
		return () => {
			if (autoPoll) clearInterval(autoPoll);
			if (searchTimer) clearTimeout(searchTimer);
			abortRefresh();
			abortDetail();
		};
	});

	$effect(() => {
		const version = ui.dataVersion;
		if (version === lastDataVersion) return;
		lastDataVersion = version;
		selectedIds = [];
		void refreshCurrent({ silent: true });
		void libraryStore.refreshStatus();
	});

	$effect(() => {
		const search = $page.url.search;
		if (!mounted || search === prevPageSearch) return;
		prevPageSearch = search;
		if (search === lastAppliedSearch) return;
		lastAppliedSearch = search;
		void applyUrlSearch(search);
	});

	async function applyUrlSearch(search: string) {
		const params = new URLSearchParams(search);
		const album = params.get('album');
		const artist = params.get('artist');
		if (album) {
			await openAlbum(album, params.get('albumArtist') ?? '', false);
			return;
		}
		if (artist) {
			await openArtist(artist, false);
			return;
		}

		abortDetail();
		detailToken += 1;
		detailLoading = false;
		selectedAlbum = null;
		selectedArtist = null;
		selectedIds = [];
		error = '';
		q = '';
		genre = '';
		format = '';

		const requested = params.get('tab');
		if (isValidTab(requested)) {
			tab = requested;
			saveTab(requested);
		} else {
			tab = readStoredTab();
		}
		tag = params.get('tag') ?? '';
		view = tab === 'tracks' ? 'list' : appearanceStore.value.defaultView;
		applyStoredSort(tab);
		if (tab === 'folders') {
			currentFolder = params.has('folder') ? params.get('folder') : '';
		}
		syncUrl();
		await refreshCurrent();
	}

	function initialise() {
		const initialSearch = $page.url.search || (typeof location !== 'undefined' ? location.search : '');
		prevPageSearch = initialSearch;
		lastAppliedSearch = initialSearch;
		mounted = true;

		if (!libraryStore.status) void libraryStore.refresh();
		if (!settingsStore.loaded) void settingsStore.load();

		void loadAlbumsBase();
		void loadArtistsBase();
		void loadFoldersBase();
		void applyUrlSearch(initialSearch);
	}

	async function restoreRecognition() {
		try {
			const status = await api.recognitionStatus();
			if (status.running) {
				autoStatus = { ...status };
				autoRunning = true;
				startAutoPolling();
			}
		} catch {
			/* recognition status is optional until the backend responds */
		}
	}

	function startAutoPolling() {
		if (autoPoll) clearInterval(autoPoll);
		autoPoll = setInterval(async () => {
			try {
				const status = await api.recognitionStatus();
				autoStatus = status;
				if (!status.running) {
					if (autoPoll) clearInterval(autoPoll);
					autoPoll = null;
					autoRunning = false;
					toast.success(
						`Recognition finished · ${status.matched} matched · ${status.needsReview} need review · ${status.failed} failed`
					);
					await refreshCurrent();
					await libraryStore.refreshStatus();
				}
			} catch {
				/* keep the last snapshot; polling retries */
			}
		}, 1200);
	}

	async function startAutoRecognize(trackIds?: number[]) {
		if (autoRunning) return;
		if (trackIds?.length) selectedIds = [];
		autoRunning = true;
		autoStatus = {
			running: true,
			processed: 0,
			total: trackIds?.length ?? unmatched,
			matched: 0,
			needsReview: 0,
			failed: 0
		};
		try {
			const result = await api.autoRecognize({
				trackIds,
				writeFileTags: settingsStore.value.writeTagsToFiles && libraryStore.writable
			});
			autoStatus = { ...result.status };
			if (!result.status.running) {
				autoRunning = false;
				toast.push('No unmatched tracks to recognize');
				await refreshCurrent();
				await libraryStore.refreshStatus();
			} else {
				startAutoPolling();
			}
		} catch (caught) {
			autoRunning = false;
			toast.error(caught instanceof Error ? caught.message : 'Could not start auto-recognition');
		}
	}

	async function cancelRecognition() {
		try {
			await api.cancelRecognition();
			toast.push('Cancelling recognition…');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not cancel recognition');
		}
	}

	function clearSelection() {
		selectedIds = [];
	}

	/** Resolve selected ids against the list currently on screen. */
	function selectedTracks(): Track[] {
		const pool = selectedAlbum
			? albumTracks
			: selectedArtist
				? artistTracks
				: tab === 'folders'
					? folderTracks
					: tracks;
		const byId = new Map(pool.map((track) => [track.id, track]));
		return selectedIds
			.map((id) => byId.get(id))
			.filter((track): track is Track => Boolean(track));
	}

	function deleteSelected() {
		const list = selectedTracks();
		if (list.length) ui.openDeleteTracks(list);
	}

	function recognizeSelected() {
		if (selectedIds.length) void startAutoRecognize([...selectedIds]);
	}

	function organizeSelected() {
		if (selectedIds.length) ui.openOrganize([...selectedIds]);
	}

	function addSelectedToPlaylist() {
		if (selectedIds.length) addTracksToPlaylist([...selectedIds]);
	}

	function trackSortParam(): string {
		const map: Record<string, string> = {
			title: 'title',
			artist: 'artist',
			album: 'album',
			added: 'added',
			plays: 'plays',
			duration: 'duration',
			year: 'year'
		};
		const base = map[sortKey] ?? 'title';
		return `${base}_${sortDir}`;
	}

	function albumSortParam(): string {
		switch (sortKey) {
			case 'title':
				return `title_${sortDir}`;
			case 'year':
				return `year_${sortDir}`;
			case 'artist':
				return 'artist_asc';
			case 'added':
				return 'added_desc';
			case 'plays':
				return 'plays_desc';
			case 'tracks':
				return 'tracks_desc';
			default:
				return 'title_asc';
		}
	}

	function artistSortParam(): string {
		switch (sortKey) {
			case 'name':
				return `name_${sortDir}`;
			case 'tracks':
				return 'tracks_desc';
			case 'albums':
				return 'albums_desc';
			case 'plays':
				return 'plays_desc';
			default:
				return 'name_asc';
		}
	}

	function sortSupportsDirection(): boolean {
		if (tab === 'tracks') return true;
		if (tab === 'albums') return sortKey === 'title' || sortKey === 'year';
		if (tab === 'artists') return sortKey === 'name';
		return false;
	}

	async function loadAlbumsBase() {
		try {
			const res = await api.albums({ sort: 'added_desc' });
			if (tab !== 'albums' && !selectedAlbum && !albums.length) albums = res.albums;
		} catch {
			/* surfaced by the active view */
		}
	}

	async function loadArtistsBase() {
		try {
			const res = await api.artists({ sort: 'name_asc' });
			if (tab !== 'artists' && !selectedArtist && !artists.length) artists = res.artists;
		} catch {
			/* surfaced by the active view */
		}
	}

	async function loadFoldersBase() {
		try {
			const res = await api.folders();
			if (tab !== 'folders' && !folders.length) folders = res.folders;
		} catch {
			/* surfaced by the active view */
		}
	}

		function trackQuery() {
		return {
			q: q.trim() || undefined,
			genre: genre || undefined,
			format: format || undefined,
			tag: tag || undefined,
			sort: trackSortParam()
		};
	}

	function loadMoreTracks() {
		if (refreshAbort || tab !== 'tracks' || view !== 'list' || nextTrackOffset >= trackTotal ||
			trackQueryKey !== JSON.stringify(trackQuery())) return;
		void refreshCurrent({ appendTracks: true });
	}

	async function refreshCurrent(options: { silent?: boolean; appendTracks?: boolean } = {}) {
		if (selectedAlbum) {
			await loadAlbumDetail();
			return;
		}
		if (selectedArtist) {
			await loadArtistDetail();
			return;
		}
		const targetTab = tab;
		const token = ++refreshToken;
		abortRefresh();
		const controller = new AbortController();
		refreshAbort = controller;

		if (!options.silent && !options.appendTracks) loading = true;
		loadingMoreTracks = Boolean(options.appendTracks);
		trackPageError = '';
		error = '';
		try {
			if (targetTab === 'tracks') {
				const query = trackQuery();
				const queryKey = JSON.stringify(query);
				const offset = options.appendTracks ? nextTrackOffset : 0;
				const result = await api.tracks({
					...query,
					limit: view === 'list' ? TRACK_PAGE_SIZE : trackLimit,
					offset
				}, controller.signal);
				if (token !== refreshToken || controller.signal.aborted ||
					queryKey !== JSON.stringify(trackQuery()) || (options.appendTracks && view !== 'list')) return;
				if (options.appendTracks) {
					const seen = new Set(tracks.map((track) => track.id));
					const appended = result.tracks.filter((track) => {
						if (seen.has(track.id)) return false;
						seen.add(track.id);
						return true;
					});
					tracks = [...tracks, ...appended];
				} else {
					tracks = result.tracks;
				}
				trackQueryKey = queryKey;
				nextTrackOffset = result.tracks.length ? result.offset + result.tracks.length : result.total;
				trackTotal = result.total;
			} else if (targetTab === 'albums') {
				const result = await api.albums(
					{ q: q.trim() || undefined, sort: albumSortParam() },
					controller.signal
				);
				if (token !== refreshToken || controller.signal.aborted) return;
				albums = result.albums;
			} else if (targetTab === 'artists') {
				const result = await api.artists(
					{ q: q.trim() || undefined, sort: artistSortParam() },
					controller.signal
				);
				if (token !== refreshToken || controller.signal.aborted) return;
				artists = result.artists;
			} else {
				const [foldersRes, tracksRes] = await Promise.all([
					folders.length ? Promise.resolve(null) : api.folders(controller.signal),
					api.tracks(
						{
							folder: currentFolder ?? '',
							q: q.trim() || undefined,
							sort: trackSortParam(),
							limit: 1000
						},
						controller.signal
					)
				]);
				if (token !== refreshToken || controller.signal.aborted) return;
				if (foldersRes) folders = foldersRes.folders;
				folderTracks = tracksRes.tracks;
			}
		} catch (caught) {
			if (token !== refreshToken || isAbortError(caught, controller)) return;
			if (options.appendTracks) {
				trackPageError = caught instanceof Error ? caught.message : 'Could not load more tracks';
			} else {
				error = caught instanceof Error ? caught.message : 'Could not load the library';
			}
		} finally {
			if (token === refreshToken) {
				loading = false;
				loadingMoreTracks = false;
				if (refreshAbort === controller) refreshAbort = null;
			}
		}
	}

	async function loadAlbumDetail() {
		if (!selectedAlbum) return;
		const albumName = selectedAlbum.album;
		const token = ++detailToken;
		abortDetail();
		const controller = new AbortController();
		detailAbort = controller;

		detailLoading = true;
		try {
			const result = await api.tracks(
				{ album: albumName, sort: 'default', limit: 1000 },
				controller.signal
			);
			if (token !== detailToken || controller.signal.aborted) return;
			albumTracks = result.tracks;
			const groupArtist = albums.find((entry) => entry.album === albumName)?.albumArtist;
			const distinct = new Set(
				albumTracks
					.map((track) => track.albumArtist?.trim())
					.filter((name): name is string => Boolean(name))
			);
			const albumArtist =
				groupArtist || (distinct.size > 1 ? 'Various Artists' : [...distinct][0] || 'Unknown Artist');
			selectedAlbum = { album: albumName, albumArtist };
		} catch (caught) {
			if (token !== detailToken || isAbortError(caught, controller)) return;
			error = caught instanceof Error ? caught.message : 'Could not load this album';
		} finally {
			if (token === detailToken) {
				detailLoading = false;
				if (detailAbort === controller) detailAbort = null;
			}
		}
	}

	async function loadArtistDetail() {
		if (!selectedArtist) return;
		const token = ++detailToken;
		abortDetail();
		const controller = new AbortController();
		detailAbort = controller;

		detailLoading = true;
		try {
			const [result, albumResult] = await Promise.all([
				api.tracks({ artist: selectedArtist, sort: 'plays_desc', limit: 500 }, controller.signal),
				api.albums({ sort: 'added_desc' }, controller.signal)
			]);
			if (token !== detailToken || controller.signal.aborted) return;
			artistTracks = result.tracks;
			albums = albumResult.albums;
		} catch (caught) {
			if (token !== detailToken || isAbortError(caught, controller)) return;
			error = caught instanceof Error ? caught.message : 'Could not load this artist';
		} finally {
			if (token === detailToken) {
				detailLoading = false;
				if (detailAbort === controller) detailAbort = null;
			}
		}
	}

	function syncUrl() {
		const params = new URLSearchParams();
		params.set('tab', tab);
		if (selectedAlbum) {
			params.set('album', selectedAlbum.album);
		} else if (selectedArtist) {
			params.set('artist', selectedArtist);
		} else if (tab === 'folders') {
			params.set('folder', currentFolder ?? '');
		}
		if (tab === 'tracks' && tag) params.set('tag', tag);
		const nextSearch = `?${params.toString()}`;
		lastAppliedSearch = nextSearch;
		try {
			replaceState(`/library${nextSearch}`, {});
		} catch {
			history.replaceState(null, '', `/library${nextSearch}`);
		}
	}

	function scrollTop() {
		requestAnimationFrame(() => document.querySelector('.content')?.scrollTo({ top: 0 }));
	}

	async function selectTab(next: Tab) {
		abortRefresh();
		refreshToken += 1;
		abortDetail();
		detailToken += 1;
		detailLoading = false;

		tab = next;
		saveTab(next);
		selectedAlbum = null;
		selectedArtist = null;
		selectedIds = [];
		error = '';
		q = '';
		genre = '';
		format = '';
		tag = '';
		applyStoredSort(next);
		view = next === 'tracks' ? 'list' : appearanceStore.value.defaultView;
		if (next === 'tracks') trackLimit = 500;
		if (next === 'folders') currentFolder = '';
		syncUrl();
		scrollTop();
		await refreshCurrent();
	}

	/** Open an album by name. `_albumArtist` is accepted for older deep links but ignored: albums
	 * are identified by name only, so lookup must not depend on the album artist. */
	async function openAlbum(album: string, _albumArtist = '', updateUrl = true) {
		abortRefresh();
		refreshToken += 1;
		if (tab !== 'albums') applyStoredSort('albums');
		tab = 'albums';
		loading = false;
		error = '';
		const knownArtist = albums.find((entry) => entry.album === album)?.albumArtist ?? '';
		selectedAlbum = { album, albumArtist: knownArtist };
		selectedArtist = null;
		selectedIds = [];
		albumTracks = [];
		if (updateUrl) syncUrl();
		scrollTop();
		await loadAlbumDetail();
	}

	async function openArtist(artist: string, updateUrl = true) {
		abortRefresh();
		refreshToken += 1;
		if (tab !== 'artists') applyStoredSort('artists');
		tab = 'artists';
		loading = false;
		error = '';
		selectedArtist = artist;
		selectedAlbum = null;
		selectedIds = [];
		artistTracks = [];
		if (updateUrl) syncUrl();
		scrollTop();
		await loadArtistDetail();
	}

	function backToTab() {
		abortDetail();
		detailToken += 1;
		detailLoading = false;
		selectedAlbum = null;
		selectedArtist = null;
		selectedIds = [];
		syncUrl();
		scrollTop();
		void refreshCurrent();
	}

	async function openFolder(path: string) {
		currentFolder = path;
		selectedIds = [];
		syncUrl();
		await refreshCurrent();
		scrollTop();
	}

	function debouncedSearch() {
		if (searchTimer) clearTimeout(searchTimer);
		searchTimer = setTimeout(() => void refreshCurrent(), 260);
	}

	function onSearchKey(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			q = '';
			void refreshCurrent();
		}
	}


	async function playAlbum(album: Album) {
		try {
			const result = await api.tracks({
				album: album.album,
				sort: 'default',
				limit: 1000
			});
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this album');
		}
	}

	async function shuffleAlbum(album: Album) {
		try {
			const result = await api.tracks({
				album: album.album,
				sort: 'default',
				limit: 1000
			});
			if (result.tracks.length) await player.playShuffled(result.tracks);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not shuffle this album');
		}
	}

	async function playArtist(artist: string) {
		if (selectedArtist === artist && artistTracks.length) {
			await player.playTracks(artistTracks, 0);
			return;
		}
		try {
			const result = await api.tracks({ artist, sort: 'plays_desc', limit: 500 });
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this artist');
		}
	}

	async function playFolder(folder: Folder) {
		try {
			const result = await api.tracks({ folder: folder.path, sort: 'default', limit: 1000 });
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this folder');
		}
	}

	function openMenu(event: MouseEvent, track: Track) {
		ui.openTrackMenu(track, event);
	}

	function addTracksToPlaylist(ids: number[]) {
		ui.openAddToPlaylist(ids, () => void refreshCurrent());
	}

	function addAlbumToQueue() {
		if (albumTracks.length) player.addToQueue(albumTracks);
	}

	function addArtistToQueue() {
		if (artistTracks.length) player.addToQueue(artistTracks);
	}
</script>

{#if showToolbar}
	<div class="pagetitle">
		<h1>Library</h1>
		<p>Search, sort, and explore every track in your collection.</p>
	</div>

	<div class="chips" role="tablist" aria-label="Library sections">
		<button
			class="chip"
			class:active={tab === 'tracks'}
			type="button"
			role="tab"
			aria-selected={tab === 'tracks'}
			onclick={() => selectTab('tracks')}
		>
			Tracks <span class="tabcount">{formatCount(counts.tracks)}</span>
		</button>
		<button
			class="chip"
			class:active={tab === 'albums'}
			type="button"
			role="tab"
			aria-selected={tab === 'albums'}
			onclick={() => selectTab('albums')}
		>
			Albums <span class="tabcount">{formatCount(counts.albums)}</span>
		</button>
		<button
			class="chip"
			class:active={tab === 'artists'}
			type="button"
			role="tab"
			aria-selected={tab === 'artists'}
			onclick={() => selectTab('artists')}
		>
			Artists <span class="tabcount">{formatCount(counts.artists)}</span>
		</button>
		<button
			class="chip"
			class:active={tab === 'folders'}
			type="button"
			role="tab"
			aria-selected={tab === 'folders'}
			onclick={() => selectTab('folders')}
		>
			Folders <span class="tabcount">{formatCount(counts.folders)}</span>
		</button>
	</div>

	<div style="height:12px"></div>
{/if}

{#if showToolbar}
	<div class="toolbar">
		<div class="searchfield">
			<Search size={15} />
			<input
				data-search-input
				type="search"
				bind:value={q}
				oninput={debouncedSearch}
				onkeydown={onSearchKey}
				placeholder={tab === 'folders'
					? 'Search files in this folder…'
					: tab === 'tracks'
						? 'Search title, artist, album, romaji, tags, or lyrics…'
						: `Search ${tab}…`}
				aria-label={`Search ${tab}`}
				title={tab === 'tracks' ? 'Tip: type #tag to filter by a search tag' : undefined}
			/>
			{#if q}
				<button
					class="searchclear"
					type="button"
					aria-label="Clear search"
					onclick={() => {
						q = '';
						void refreshCurrent();
					}}
				>
					<X size={14} />
				</button>
			{/if}
		</div>

		{#if tab === 'tracks'}
			<select bind:value={genre} onchange={() => refreshCurrent()} aria-label="Filter by genre">
				<option value="">All genres</option>
				{#each libraryStore.status?.genres ?? [] as option (option)}
					<option value={option}>{option}</option>
				{/each}
			</select>
			<select bind:value={format} onchange={() => refreshCurrent()} aria-label="Filter by format">
				<option value="">All formats</option>
				{#each libraryStore.status?.formats ?? [] as option (option)}
					<option value={option}>{option.toUpperCase()}</option>
				{/each}
			</select>
			<select bind:value={tag} onchange={() => refreshCurrent()} aria-label="Filter by search tag">
				<option value="">All tags</option>
				{#if tag && !(libraryStore.status?.tags ?? []).includes(tag)}
					<option value={tag}>#{tag}</option>
				{/if}
				{#each libraryStore.status?.tags ?? [] as option (option)}
					<option value={option}>#{option}</option>
				{/each}
			</select>
		{/if}

		{#if tab !== 'folders'}
			<div class="sortcontrol">
				<select
					bind:value={sortKey}
					onchange={() => {
						saveSort();
						void refreshCurrent();
					}}
					aria-label="Sort by"
				>
					{#each sortOptions as option (option.value)}
						<option value={option.value}>{option.label}</option>
					{/each}
				</select>
				<button
					class="sortdir"
					type="button"
					onclick={() => {
						if (!sortSupportsDirection()) return;
						sortDir = sortDir === 'asc' ? 'desc' : 'asc';
						saveSort();
						void refreshCurrent();
					}}
					disabled={!sortSupportsDirection()}
					aria-label={sortDir === 'asc' ? 'Ascending' : 'Descending'}
					title={sortSupportsDirection() ? (sortDir === 'asc' ? 'Ascending' : 'Descending') : 'This sort order is fixed'}
				>
					{#if sortDir === 'asc'}<ArrowUp size={14} />{:else}<ArrowDown size={14} />{/if}
				</button>
			</div>

			<div class="viewtoggle" role="group" aria-label="View mode">
				<button
					class:active={view === 'grid'}
					type="button"
					onclick={() => (view = 'grid')}
					aria-pressed={view === 'grid'}
					aria-label="Grid view"
					title="Grid view"
				>
					<LayoutGrid size={15} />
				</button>
				<button
					class:active={view === 'list'}
					type="button"
					onclick={() => (view = 'list')}
					aria-pressed={view === 'list'}
					aria-label="List view"
					title="List view"
				>
					<List size={15} />
				</button>
			</div>

			{#if view === 'grid'}
				<label class="zoomcontrol">
					Card size
					<input
						type="range"
						min="130"
						max="220"
						step="5"
						bind:value={cardSize}
						style="--fill:{((cardSize - 130) / 90) * 100}%"
						aria-label="Card size"
					/>
				</label>
			{/if}
		{/if}

		{#if tab === 'tracks' || tab === 'albums'}
			<button
				class="tonal"
				type="button"
				onclick={() => startAutoRecognize()}
				disabled={autoRunning || unmatched === 0}
				title={unmatched === 0 ? 'No unmatched tracks' : 'Recognize unmatched tracks automatically'}
			>
				{#if autoRunning}<Loader2 size={13} class="spin" />{:else}<Sparkles size={13} />{/if}
				Auto-recognize ({unmatched})
			</button>
		{/if}

		<button
			class="tonal"
			type="button"
			onclick={() => (duplicatesOpen = true)}
			title="Find duplicate songs in your library"
		>
			<Layers size={13} /> Find duplicates
		</button>

		<button class="textbtn" type="button" onclick={() => refreshCurrent()} title="Refresh">
			<RefreshCw size={13} class={loading ? 'spin' : ''} /> Refresh
		</button>
	</div>
{/if}

{#if autoRunning || autoStatus?.running}
	<div class="recognitionprogress" aria-live="polite">
		<Sparkles size={14} />
		<div class="recognitionbar">
			<span style="width:{autoProgress}%"></span>
		</div>
		<span class="recognitionreadout tabular">
			Recognizing {autoStatus?.processed ?? 0} / {autoStatus?.total ?? unmatched}
			· {autoStatus?.matched ?? 0} matched
			· {autoStatus?.needsReview ?? 0} review
			· {autoStatus?.failed ?? 0} failed
		</span>
		<button class="outlined" type="button" onclick={cancelRecognition}>Cancel</button>
	</div>
{/if}

{#if selectedIds.length}
	<div class="selectionbar" role="region" aria-label="Selected track actions">
		<span class="selectioncount tabular">{selectedIds.length} selected</span>
		<button class="tonal" type="button" onclick={recognizeSelected} disabled={autoRunning}>
			<Sparkles size={13} /> Recognize
		</button>
		<button class="tonal" type="button" onclick={organizeSelected}>
			<FolderTree size={13} /> Organize files…
		</button>
		<button class="tonal" type="button" onclick={addSelectedToPlaylist}>
			<ListPlus size={13} /> Add to Playlist
		</button>
		<button class="tonal" type="button" onclick={() => ui.openBatchTags(selectedIds)}>
			<Tag size={13} /> Tag selected
		</button>
		<button
			class="tonal dangerbtn"
			type="button"
			onclick={deleteSelected}
			disabled={!libraryStore.writable}
			title={libraryStore.writable
				? 'Delete the selected audio files and lyrics'
				: 'Library storage is read-only'}
		>
			<Trash2 size={13} /> Delete
		</button>
		<button class="outlined" type="button" onclick={clearSelection}>
			<X size={13} /> Clear
		</button>
	</div>
{/if}

{#if selectedAlbum}
	<button class="textbtn backbtn" type="button" onclick={backToTab}>
		<ChevronLeft size={14} /> Back to albums
	</button>
	<div class="detailhero">
		<div class="detailart">
			<Cover
				src={albumTracks[0]?.artworkUrl ?? null}
				alt={`${selectedAlbum.album} cover`}
				cls="coverfill"
				loading="eager"
			/>
		</div>
		<div class="detailinfo">
			<span class="eyebrow">ALBUM</span>
			<h1>{selectedAlbum.album}</h1>
			<div class="detailmeta">
				{#if selectedAlbum.albumArtist === 'Various Artists'}
					<span>{selectedAlbum.albumArtist}</span>
				{:else}
					<button
						class="textbtn"
						type="button"
						style="padding:0;color:var(--text)"
						onclick={() => openArtist(selectedAlbum?.albumArtist ?? '')}
					>
						{selectedAlbum.albumArtist || 'Unknown artist'}
					</button>
				{/if}
				{#if albumTracks[0]?.year}<span>· {albumTracks[0].year}</span>{/if}
				<span>· {albumTracks.length} tracks</span>
				<span>· {formatTime(albumTracks.reduce((sum, track) => sum + track.durationSecs, 0))}</span>
				{#each albumFormats as fmt (fmt)}
					<span class="pill">{fmt}</span>
				{/each}
			</div>
			<div class="actions">
				<button
					class="filled"
					type="button"
					disabled={!albumTracks.length}
					onclick={() => player.playTracks(albumTracks, 0)}
				>
					<Play size={14} /> Play album
				</button>
				<button class="tonal" type="button" disabled={!albumTracks.length} onclick={() => player.playShuffled(albumTracks)}>
					<Shuffle size={14} /> Shuffle
				</button>
				<button class="outlined" type="button" disabled={!albumTracks.length} onclick={addAlbumToQueue}>
					<ListPlus size={14} /> Add to queue
				</button>
				<button
					class="outlined"
					type="button"
					disabled={!albumTracks.length}
					onclick={() => addTracksToPlaylist(albumTracks.map((track) => track.id))}
				>
					Add to playlist
				</button>
				<button
					class="outlined"
					type="button"
					disabled={!albumTracks.length}
					onclick={() => ui.openOrganize(albumTracks.map((track) => track.id))}
				>
					<FolderTree size={14} /> Organize files…
				</button>
			</div>
		</div>
	</div>

	{#if detailLoading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading album…</div>
	{:else if albumDiscs.length}
		{#each albumDiscs as [disc, discTracks] (disc)}
			<div class="discgroup">
				{#if albumDiscs.length > 1}<h3>Disc {disc}</h3>{/if}
				<TrackTable
					tracks={discTracks}
					onplay={(track) => player.playSingleTrack(track)}
					onmenu={openMenu}
					showAlbum={false}
					showFormat
					selectable
					selected={selectedIds}
					onselectionchange={(ids) => (selectedIds = ids)}
				/>
			</div>
		{/each}
	{:else}
		<div class="emptystate"><Disc3 size={22} /><strong>No tracks found</strong></div>
	{/if}
{:else if selectedArtist}
	<button class="textbtn backbtn" type="button" onclick={backToTab}>
		<ChevronLeft size={14} /> Back to artists
	</button>
	<div class="detailhero">
		<div class="detailart" style="border-radius:50%">
			{#if artistTracks[0]?.artworkUrl}
				<Cover src={artistTracks[0].artworkUrl} alt={`${selectedArtist} artwork`} cls="coverfill" />
			{:else}
				<div class="artistmonogram">{selectedArtist.slice(0, 1).toUpperCase()}</div>
			{/if}
		</div>
		<div class="detailinfo">
			<span class="eyebrow">ARTIST</span>
			<h1>{selectedArtist}</h1>
			<div class="detailmeta">
				<span>{artistTracks.length} tracks</span>
				<span>· {artistAlbums.length} albums</span>
				<span>· {formatCount(artistTracks.reduce((sum, track) => sum + track.playCount, 0))} plays</span>
			</div>
			<div class="actions">
				<button class="filled" type="button" disabled={!artistTracks.length} onclick={() => playArtist(selectedArtist ?? '')}>
					<Play size={14} /> Play artist
				</button>
				<button class="tonal" type="button" disabled={!artistTracks.length} onclick={() => player.playShuffled(artistTracks)}>
					<Shuffle size={14} /> Shuffle
				</button>
				<button class="outlined" type="button" disabled={!artistTracks.length} onclick={addArtistToQueue}>
					<ListPlus size={14} /> Add to queue
				</button>
				<button
					class="outlined"
					type="button"
					disabled={!artistTracks.length}
					onclick={() => addTracksToPlaylist(artistTracks.map((track) => track.id))}
				>
					Add to playlist
				</button>
			</div>
		</div>
	</div>

	{#if detailLoading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading artist…</div>
	{:else}
		{#if artistTracks.length}
			<div class="sectionline"><h2>Top tracks</h2></div>
			<TrackTable
				tracks={artistTracks}
				onplay={(track) => player.playSingleTrack(track)}
				onmenu={openMenu}
				showFormat
				selectable
				selected={selectedIds}
				onselectionchange={(ids) => (selectedIds = ids)}
			/>
		{:else}
			<div class="emptystate"><Users size={22} /><strong>No tracks found</strong></div>
		{/if}

		{#if artistAlbums.length}
			<div class="sectionline"><h2>Discography</h2></div>
			<div class="cardgrid">
				{#each artistAlbums as album (album.album)}
					<article class="librarycard" oncontextmenu={(event) => ui.openAlbumMenu(album, event)}>
						<div class="coverwrap">
							<Cover src={album.artworkUrl} alt={`${album.album} cover`} />
							<button class="coveropen" type="button" aria-label={`Open ${album.album}`} onclick={() => openAlbum(album.album)}></button>
							<button
								class="iconbtn cardmenu"
								type="button"
								aria-label={`Actions for ${album.album}`}
								title="Album actions"
								onclick={(event) => ui.openAlbumMenu(album, event)}
							>
								<MoreVertical size={15} />
							</button>
							<button class="quickplay" type="button" aria-label={`Play ${album.album}`} onclick={() => playAlbum(album)}>
								<Play size={14} />
							</button>
						</div>
						<strong>{album.album}</strong>
						<small>{album.trackCount} tracks{#if album.year} · {album.year}{/if}</small>
					</article>
				{/each}
			</div>
		{/if}
	{/if}
{:else if tab === 'albums'}
	{#if loading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading albums…</div>
	{:else if !albums.length}
		<div class="emptystate"><Disc3 size={22} /><strong>No albums found</strong><span>Try a different search or scan your library.</span></div>
	{:else if view === 'grid'}
		<div class="cardgrid" style="--library-card-width:{cardSize}px">
			{#each albums as album (album.album)}
				<article class="librarycard" oncontextmenu={(event) => ui.openAlbumMenu(album, event)}>
					<div class="coverwrap">
						<Cover src={album.artworkUrl} alt={`${album.album} cover`} />
						<button class="coveropen" type="button" aria-label={`Open ${album.album}`} onclick={() => openAlbum(album.album)}></button>
						<button
							class="iconbtn cardmenu"
							type="button"
							aria-label={`Actions for ${album.album}`}
							title="Album actions"
							onclick={(event) => ui.openAlbumMenu(album, event)}
						>
							<MoreVertical size={15} />
						</button>
						<button class="quickplay" type="button" aria-label={`Play ${album.album}`} onclick={() => playAlbum(album)}>
							<Play size={14} />
						</button>
					</div>
					<strong>{album.album}</strong>
					<small>{album.albumArtist}{#if album.year} · {album.year}{/if}</small>
				</article>
			{/each}
		</div>
	{:else}
		<div class="tablewrap">
			<table class="queuetable">
				<thead>
					<tr>
						<th><span>Album</span></th>
						<th><span>Artist</span></th>
						<th style="width:70px"><span>Tracks</span></th>
						<th style="width:64px"><span>Year</span></th>
						<th style="width:74px;text-align:right"><span>Duration</span></th>
						<th style="width:76px" aria-label="Actions"></th>
					</tr>
				</thead>
				<tbody>
					{#each albums as album (album.album)}
						<tr
							ondblclick={() => openAlbum(album.album)}
							oncontextmenu={(event) => ui.openAlbumMenu(album, event)}
						>
							<td>
								<button type="button" class="trackcell" style="border:0;background:none;text-align:left" onclick={() => openAlbum(album.album)}>
									<Cover src={album.artworkUrl} alt="" />
									<span class="trackcelltext"><span class="tracktitle">{album.album}</span><small>{album.trackCount} tracks</small></span>
								</button>
							</td>
							<td class="muted">{album.albumArtist}</td>
							<td class="tabular muted">{album.trackCount}</td>
							<td class="tabular muted">{album.year ?? '—'}</td>
							<td class="durationcell">{formatTime(album.durationSecs)}</td>
							<td>
								<div class="rowactions">
									<button class="iconbtn" type="button" aria-label={`Play ${album.album}`} onclick={() => playAlbum(album)}><Play size={14} /></button>
									<button
										class="iconbtn"
										type="button"
										aria-label={`Actions for ${album.album}`}
										title="Album actions"
										onclick={(event) => ui.openAlbumMenu(album, event)}
									>
										<MoreVertical size={15} />
									</button>
								</div>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
{:else if tab === 'artists'}
	{#if loading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading artists…</div>
	{:else if !artists.length}
		<div class="emptystate"><Users size={22} /><strong>No artists found</strong><span>Try a different search or scan your library.</span></div>
	{:else if view === 'grid'}
		<div class="cardgrid" style="--library-card-width:{cardSize}px">
			{#each artists as artist (artist.artist)}
				<article class="librarycard artistcard">
					<div class="coverwrap">
						{#if artist.artworkUrl}
							<Cover src={artist.artworkUrl} alt={`${artist.artist} artwork`} />
						{:else}
							<div class="artistmonogram">{artist.artist.slice(0, 1).toUpperCase()}</div>
						{/if}
						<button class="coveropen" type="button" aria-label={`Open ${artist.artist}`} onclick={() => openArtist(artist.artist)}></button>
						<button class="quickplay" type="button" aria-label={`Play ${artist.artist}`} onclick={() => playArtist(artist.artist)}>
							<Play size={14} />
						</button>
					</div>
					<strong>{artist.artist}</strong>
					<small>{artist.albumCount} albums · {artist.trackCount} tracks</small>
				</article>
			{/each}
		</div>
	{:else}
		<div class="tablewrap">
			<table class="queuetable">
				<thead>
					<tr>
						<th><span>Artist</span></th>
						<th style="width:70px"><span>Albums</span></th>
						<th style="width:70px"><span>Tracks</span></th>
						<th style="width:64px"><span>Plays</span></th>
						<th style="width:42px" aria-label="Play"></th>
					</tr>
				</thead>
				<tbody>
					{#each artists as artist (artist.artist)}
						<tr ondblclick={() => openArtist(artist.artist)}>
							<td>
								<button type="button" class="trackcell" style="border:0;background:none;text-align:left" onclick={() => openArtist(artist.artist)}>
									{#if artist.artworkUrl}
										<Cover src={artist.artworkUrl} alt="" />
									{:else}
										<span class="leader-monogram">{artist.artist.slice(0, 1).toUpperCase()}</span>
									{/if}
									<span class="trackcelltext"><span class="tracktitle">{artist.artist}</span><small>{artist.albumCount} albums</small></span>
								</button>
							</td>
							<td class="tabular muted">{artist.albumCount}</td>
							<td class="tabular muted">{artist.trackCount}</td>
							<td class="tabular muted">{artist.playCount}</td>
							<td><button class="iconbtn" type="button" aria-label={`Play ${artist.artist}`} onclick={() => playArtist(artist.artist)}><Play size={14} /></button></td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
{:else if tab === 'tracks'}
	{#if loading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading tracks…</div>
	{:else if !tracks.length}
		<div class="emptystate"><Disc3 size={22} /><strong>No tracks found</strong><span>Try a different search, filter, or scan your library.</span></div>
	{:else if view === 'grid'}
		<div class="cardgrid" style="--library-card-width:{cardSize}px">
			{#each tracks as track (track.id)}
				<article
					class="librarycard"
					oncontextmenu={(event) => openMenu(event, track)}
				>
					<div class="coverwrap">
						<Cover src={track.artworkUrl} alt={`${track.album} cover`} />
						<button class="coveropen" type="button" aria-label={`Play ${track.title}`} onclick={() => player.playSingleTrack(track)}></button>
						<button
							class="quickplay queuefloat"
							type="button"
							aria-label={`Add ${track.title} to queue`}
							title="Add to queue"
							onclick={() => player.addToQueue(track)}
						>
							<ListPlus size={14} />
						</button>
						<button class="quickplay" type="button" aria-label={`Play ${track.title}`} onclick={() => player.playSingleTrack(track)}>
							<Play size={14} />
						</button>
					</div>
					<strong>{track.title}</strong>
					<small>{track.artist} · {formatTime(track.durationSecs)}</small>
				</article>
			{/each}
		</div>
		{#if trackTotal > tracks.length}
			<div class="pageactions" style="justify-content:flex-start;margin-top:8px">
				<button
					class="outlined"
					type="button"
					onclick={() => {
						trackLimit = Math.min(5000, trackLimit + 500);
						void refreshCurrent();
					}}
				>
					Load more tracks
				</button>
				<span class="muted" style="font-size:10.5px">
					Showing {tracks.length} of {formatCount(trackTotal)}
				</span>
			</div>
		{/if}
	{:else}
		<TrackTable
			tracks={tracks}
			onplay={(track) => player.playSingleTrack(track)}
			onmenu={openMenu}
			selectable
			selected={selectedIds}
			onselectionchange={(ids) => (selectedIds = ids)}
			q={q.trim()}
			ontagclick={(value) => {
				tag = value;
				void refreshCurrent();
			}}
		/>
		{#if nextTrackOffset < trackTotal}
			<div class="pageactions" style="justify-content:flex-start;margin-top:8px">
				<button class="outlined" type="button" onclick={loadMoreTracks} disabled={loadingMoreTracks}>
					{loadingMoreTracks ? 'Loading tracks…' : 'Load more tracks'}
				</button>
				<span class="muted" style="font-size:10.5px" aria-live="polite">
					Showing {tracks.length} of {formatCount(trackTotal)}
				</span>
				{#if trackPageError}<span role="alert">{trackPageError}</span>{/if}
			</div>
		{/if}
	{/if}
{:else}
	<div class="breadcrumbs">
		<button type="button" onclick={() => openFolder('')} title="Library root">
			<Home size={12} /> Library root
		</button>
		{#each breadcrumbParts as part (part.path)}
			<span class="sep"><ChevronRight size={11} /></span>
			<button type="button" onclick={() => openFolder(part.path)} title={part.path}>{part.name}</button>
		{/each}
	</div>

	{#if currentFolder}
		<div class="pageactions" style="justify-content:flex-start;margin-bottom:10px">
			<button
				class="outlined"
				type="button"
				onclick={() => playFolder({ path: currentFolder ?? '', name: currentFolder ?? '', trackCount: folderTracks.length, durationSecs: 0 })}
				disabled={!folderTracks.length}
			>
				<Play size={14} /> Play folder
			</button>
		</div>
	{/if}

	{#if childFolders.length}
		<div class="tablewrap" style="margin-bottom:14px">
			{#each childFolders as folder (folder.path)}
				<div class="folderrow">
					<button class="folderopen" type="button" onclick={() => openFolder(folder.path)} title={folder.path}>
						<span class="foldericon"><FolderIcon size={17} /></span>
						<span class="foldertext">
							<strong>{folder.name}</strong>
							<small>{folder.trackCount} tracks · {formatTime(folder.durationSecs)}</small>
						</span>
					</button>
					<button class="textbtn" type="button" onclick={() => playFolder(folder)}>
						<Play size={13} /> Play
					</button>
					<ChevronRight size={14} class="muted" />
				</div>
			{/each}
		</div>
	{/if}

	{#if loading}
		<div class="loadingline"><Loader2 size={15} class="spin" /> Loading files…</div>
	{:else if folderTracks.length}
		<TrackTable
			tracks={folderTracks}
			onplay={(track) => player.playSingleTrack(track)}
			onmenu={openMenu}
			selectable
			selected={selectedIds}
			onselectionchange={(ids) => (selectedIds = ids)}
		/>
	{:else if !childFolders.length}
		<div class="emptystate"><FolderIcon size={22} /><strong>This folder is empty</strong><span>No audio files were found here.</span></div>
	{/if}
{/if}

{#if error}
	<div class="notice" style="margin-top:12px" role="alert">{error}</div>
{/if}

<DuplicatesModal open={duplicatesOpen} onclose={() => (duplicatesOpen = false)} />
