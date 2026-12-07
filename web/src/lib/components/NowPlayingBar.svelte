<script lang="ts">
	import { onMount } from 'svelte';
	import {
		Bookmark,
		Cast,
		ChevronDown,
		Columns2,
		GripVertical,
		Headphones,
		ListMusic,
		ListPlus,
		Menu,
		Monitor,
		MoreHorizontal,
		Music2,
		Pause,
		Pencil,
		Play,
		Power,
		Radio,
		RefreshCw,
		Repeat,
		Repeat1,
		Save,
		Search,
		Shuffle,
		SkipBack,
		SkipForward,
		Smartphone,
		Sparkles,
		Square,
		Volume2,
		VolumeX,
		X
	} from 'lucide-svelte';
	import {
		api,
		type CastDiscover,
		type CastReceiver,
		type Device,
		type LyricsSearchResult
	} from '$lib/stores/api';
	import { player, type RemoteTarget, type SheetTab } from '$lib/stores/player.svelte';
	import { radioStore } from '$lib/stores/radio.svelte';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatBitrate, formatSampleRate, formatTime } from '$lib/format';
	import Cover from './Cover.svelte';
	import Modal from './Modal.svelte';
	import ListeningHost from './ListeningHost.svelte';
	import AddToPlaylistModal from './AddToPlaylistModal.svelte';

	let showRemaining = $state(false);
	let deviceOpen = $state(false);
	let bridgeSwitchTarget = $state<{ kind: 'browser' | RemoteTarget['kind']; id: string } | null>(null);
	let bridgeClients = $state<{ id: string; name: string }[]>([]);
	let bridgeAvailability = $state<Record<string, 'reachable' | 'unavailable' | 'unknown' | undefined>>({});
	let bridgeOptions = $derived(
		player.remote?.kind === 'mediabridge' && !bridgeClients.some((client) => client.id === player.remote?.id)
			? [...bridgeClients, { id: player.remote.id, name: player.remote.name }]
			: bridgeClients
	);
	let bridgeStatusLoading = $state(false);
	let bridgeStatusFailed = $state(false);
	let bridgeError = $state('');
	let devices = $state<Device[]>([]);
	let cast = $state<CastDiscover | null>(null);
	let devicesLoading = $state(false);
	let castLoading = $state(false);
	let castError = $state('');
	let pairingId = $state<string | null>(null);
	let disconnectingCast = $state(false);
	let lightbox = $state(false);
	let addOpen = $state(false);
	let lyricsEdit = $state(false);
	let lyricsDraft = $state('');
	let savingLyrics = $state(false);
	let savingQueue = $state(false);
	let dragIndex = $state<number | null>(null);
	let dragOver = $state<number | null>(null);
	let manualPaused = $state(false);
	let manualTimer: ReturnType<typeof setTimeout> | null = null;
	let lyricsList = $state<HTMLDivElement | null>(null);
	let castTrigger = $state<HTMLButtonElement | null>(null);
	let popoverEl = $state<HTMLDivElement | null>(null);
	let disconnectBtn = $state<HTMLButtonElement | null>(null);

	let titleBox = $state<HTMLDivElement | null>(null);
	let titleSpan = $state<HTMLSpanElement | null>(null);
	let marquee = $state(false);
	let shift = $state(0);
	let marqueeDuration = $state(16);
	let lyricsSourceChoice = $state<'auto' | 'lrclib' | 'netease' | 'lyricsify' | 'spotify'>('auto');
	let splitLyrics = $state(false);
	let splitVariantId = $state<string | null>(null);
	let savedForLater = $state(false);
	let savingLater = $state(false);
	let lyricsSearchOpen = $state(false);
	let lyricsSearchQuery = $state('');
	let lyricsSearchSource = $state<'all' | 'lrclib' | 'netease' | 'lyricsify'>('all');
	let lyricsSearchLoading = $state(false);
	let lyricsSearchResults = $state<LyricsSearchResult[]>([]);
	let lyricsSearchError = $state('');
	let lyricsPreviewId = $state<string | null>(null);
	let applyingLyricsId = $state<string | null>(null);

	function openLyricsSearch() {
		const track = player.current;
		const artist = track?.artist && track.artist !== 'Unknown Artist' ? track.artist : '';
		lyricsSearchQuery = [artist, track?.title ?? ''].filter(Boolean).join(' ').trim();
		lyricsSearchResults = [];
		lyricsSearchError = '';
		lyricsPreviewId = null;
		lyricsSearchOpen = true;
		if (lyricsSearchQuery) void runLyricsSearch();
	}

	async function runLyricsSearch() {
		const q = lyricsSearchQuery.trim();
		if (!q) return;
		lyricsSearchLoading = true;
		lyricsSearchError = '';
		try {
			const res = await api.searchLyrics(q, lyricsSearchSource);
			lyricsSearchResults = res.results;
		} catch (caught) {
			lyricsSearchError = caught instanceof Error ? caught.message : 'Lyrics search failed';
		} finally {
			lyricsSearchLoading = false;
		}
	}

	async function pickSearchLyrics(item: LyricsSearchResult) {
		applyingLyricsId = item.id;
		try {
			const ok = await player.applyLyrics({
				synced: item.synced,
				plain: item.plain,
				source: item.source
			});
			if (ok) lyricsSearchOpen = false;
		} finally {
			applyingLyricsId = null;
		}
	}

	function lyricsSnippet(item: LyricsSearchResult): string {
		const text = (item.plain || item.synced || '').trim();
		return text
			.split(/\r?\n/)
			.map((l) => l.replace(/^\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]\s*/, '').trim())
			.filter(Boolean)
			.slice(0, 4)
			.join(' / ');
	}

	const lyricsSourceLabel = $derived.by(() => {
		const src = player.lyrics?.source?.trim().toLowerCase();
		if (!src) return '';
		if (src === 'spotify') return 'Spotify';
		if (src === 'lrclib') return 'LRCLIB';
		if (src === 'netease') return 'NetEase';
		if (src === 'lyricsify') return 'Lyricsify';
		if (src === 'embedded') return 'Embedded';
		if (src === 'manual') return 'Manual';
		if (src === 'sidecar') return 'Sidecar';
		return src;
	});

	const secondaryCandidates = $derived(
		player.lyricsVariants.filter((v) => v.id !== player.activeLyricsVariant?.id)
	);

	const effectiveSplitVariantId = $derived.by(() => {
		if (!splitLyrics || !secondaryCandidates.length) return null;
		if (splitVariantId && secondaryCandidates.some((v) => v.id === splitVariantId)) {
			return splitVariantId;
		}
		const preferred =
			secondaryCandidates.find((v) => v.label.toLowerCase() === 'english') ??
			secondaryCandidates.find((v) => v.kind === 'romaji') ??
			secondaryCandidates[0];
		return preferred?.id ?? null;
	});

	const effectiveSplitVariant = $derived(
		effectiveSplitVariantId
			? (player.lyricsVariants.find((v) => v.id === effectiveSplitVariantId) ?? null)
			: null
	);

	const splitLyricsLines = $derived(
		effectiveSplitVariantId ? player.lyricsLinesFor(effectiveSplitVariantId) : []
	);
	const splitLyricsPlain = $derived(
		effectiveSplitVariantId ? player.lyricsPlainFor(effectiveSplitVariantId) : null
	);
	const splitSecondaryLoading = $derived(
		Boolean(
			effectiveSplitVariant &&
				((effectiveSplitVariant.kind === 'romaji' && player.romajiLoading) ||
					(effectiveSplitVariant.kind === 'english' && player.englishLoading))
		)
	);

	$effect(() => {
		if (splitLyrics && effectiveSplitVariantId) {
			void player.ensureLyricsVariant(effectiveSplitVariantId);
		}
	});

	$effect(() => {
		const id = player.current?.id;
		const _ver = ui.dataVersion;
		if (!id) {
			savedForLater = false;
			return;
		}
		let cancelled = false;
		void api
			.trackPlaylists(id)
			.then((res) => {
				if (cancelled) return;
				savedForLater = res.playlists.some(
					(p) => p.name.trim().toLowerCase() === 'saved for later'
				);
			})
			.catch(() => {
				if (!cancelled) savedForLater = false;
			});
		return () => {
			cancelled = true;
		};
	});

	async function toggleSaveForLater() {
		const track = player.current;
		if (!track || savingLater) return;
		savingLater = true;
		try {
			const res = await api.saveForLater(track.id);
			savedForLater = res.saved;
			void libraryStore.refreshPlaylists();
			ui.notifyDataChanged();
			if (res.saved) {
				toast.success(`Saved to "${res.playlistName}"`);
			} else {
				toast.push(`Removed from "${res.playlistName}"`);
			}
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not update Saved for Later');
		} finally {
			savingLater = false;
		}
	}

	const displayTrack = $derived(player.current ?? player.lastTrack);
	const logo = $derived(appearanceStore.value.logoUrl || '/logo.svg');
	const seekMax = $derived(Math.max(player.duration, player.current?.durationSecs ?? 0, 1));
	const castInfo = $derived(player.remote?.kind === 'cast' ? player.castNowPlaying : null);
	const npTitle = $derived(castInfo?.title || player.current?.title || '');
	const npArtist = $derived(castInfo?.artist || player.current?.artist || '');
	const npAlbum = $derived(castInfo?.album || player.current?.album || '');
	const npArtwork = $derived(castInfo?.image || player.current?.artworkUrl || null);
	const radioActive = $derived(radioStore.active && radioStore.current !== null);
	const castTargetName = $derived(player.remote?.kind === 'cast' ? player.remote.name : '');
	const barArtwork = $derived(
		radioActive ? radioStore.artworkUrl : (displayTrack?.artworkUrl ?? null)
	);
	const barVolume = $derived(
		radioActive ? radioStore.volume : player.muted ? 0 : player.volume
	);
	const detectedReceivers = $derived(
		(cast?.receivers ?? []).filter(
			(receiver) => receiver.id && !(cast?.paired ?? []).some((paired) => paired.id === receiver.id)
		)
	);
	/** Paired receivers other than the active cast target (kept in the top card). */
	const switchableReceivers = $derived(
		(cast?.paired ?? []).filter(
			(receiver) => !(player.remote?.kind === 'cast' && player.remote.id === receiver.id)
		)
	);

	const activeLine = $derived.by(() => {
		const lines = player.lyricsLines;
		let active = -1;
		for (let i = 0; i < lines.length; i++) {
			if (lines[i].time <= player.time + 0.2) active = i;
			else break;
		}
		return active;
	});

	const formatBadge = $derived.by(() => {
		const track = player.current;
		if (!track) return '';
		const parts = [track.format.toUpperCase()];
		const rate = formatSampleRate(track.sampleRate);
		const bitrate = formatBitrate(track.bitrate);
		if (rate) parts.push(rate);
		if (bitrate) parts.push(bitrate);
		return parts.join(' · ');
	});

	$effect(() => {
		void player.current?.title;
		void player.castNowPlaying?.title;
		void player.expanded;
		const frame = requestAnimationFrame(measureTitle);
		return () => cancelAnimationFrame(frame);
	});

	$effect(() => {
		const box = titleBox;
		if (!box) return;
		const observer = new ResizeObserver(() => measureTitle());
		observer.observe(box);
		return () => observer.disconnect();
	});

	$effect(() => {
		const active = activeLine;
		const list = lyricsList;
		if (active < 0 || !list || manualPaused) return;
		const line = list.querySelector<HTMLElement>(`[data-line="${active}"]`);
		if (!line) return;
		const reduced =
			typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
		list.scrollTo({
			top: Math.max(0, line.offsetTop - list.clientHeight / 2 + line.clientHeight / 2),
			behavior: reduced ? 'auto' : 'smooth'
		});
	});

	let localPlayingBefore = false;

	$effect(() => {
		const playing = player.playing;
		if (playing && !localPlayingBefore && (radioStore.active || radioStore.playing)) {
			radioStore.stop();
		}
		localPlayingBefore = playing;
	});

	// Escape closes the device popover and returns focus to the Cast trigger.
	$effect(() => {
		if (!deviceOpen) return;
		const onKeydown = (event: KeyboardEvent) => {
			if (event.key !== 'Escape') return;
			event.preventDefault();
			closeDevicePicker();
		};
		window.addEventListener('keydown', onKeydown);
		return () => window.removeEventListener('keydown', onKeydown);
	});

	// Focus the Disconnect action when casting, otherwise the first actionable row.
	$effect(() => {
		if (!deviceOpen) return;
		const target =
			player.remote?.kind === 'cast'
				? disconnectBtn
				: popoverEl?.querySelector<HTMLElement>('button:not([disabled]), a[href]');
		target?.focus();
	});

	onMount(() => {
		const onResize = () => measureTitle();
		window.addEventListener('resize', onResize);
		return () => {
			window.removeEventListener('resize', onResize);
			if (manualTimer) clearTimeout(manualTimer);
		};
	});

	function measureTitle() {
		if (!titleBox || !titleSpan) return;
		const overflow = titleSpan.scrollWidth > titleBox.clientWidth + 2;
		marquee = overflow;
		shift = overflow ? Math.min(0, titleBox.clientWidth - titleSpan.scrollWidth) : 0;
		marqueeDuration = Math.max(11, Math.min(24, Math.abs(shift) / 22 + 8));
	}

	function toggleDevicePicker() {
		deviceOpen = !deviceOpen;
		if (deviceOpen) {
			void scanCast();
			if (!radioActive) {
				void loadDevices();
				void refreshBridgeStatus();
			}
		}
	}

	async function refreshBridgeStatus() {
		if (bridgeStatusLoading) return;
		bridgeStatusLoading = true;
		bridgeStatusFailed = false;
		try {
			const selectedOutput = player.remote;
			const { clients } = await api.mediaBridgeClients();
			bridgeClients = clients.map(({ id, name }) => ({ id, name }));
			bridgeAvailability = {};
			await Promise.all(clients.map(async ({ id }) => {
				try {
					const status = await api.mediaBridgeStatus(id);
					bridgeAvailability[id] = status.configured && status.available ? 'reachable' : 'unavailable';
					if (selectedOutput?.kind === 'mediabridge' && selectedOutput.id === id && player.remote === selectedOutput) {
						player.bridgeStatus = status;
					}
				} catch {
					bridgeAvailability[id] = 'unknown';
				}
			}));
		} catch {
			bridgeStatusFailed = true;
		} finally {
			bridgeStatusLoading = false;
		}
	}

	function closeDevicePicker() {
		deviceOpen = false;
		castTrigger?.focus();
	}

	async function loadDevices() {
		if (devicesLoading) return;
		devicesLoading = true;
		try {
			devices = (await api.devices()).devices;
		} catch {
			devices = [];
		} finally {
			devicesLoading = false;
		}
	}

	async function scanCast() {
		if (castLoading) return;
		castLoading = true;
		castError = '';
		try {
			cast = await api.discoverCast();
			if (!cast.available) castError = cast.error || 'Chromecast bridge unavailable.';
		} catch (error) {
			castError = error instanceof Error ? error.message : 'Chromecast discovery failed.';
		} finally {
			castLoading = false;
		}
	}

	async function chooseRemote(target: RemoteTarget | null) {
		if (bridgeSwitchTarget) return;
		if (target?.kind === 'mediabridge' || player.remote?.kind === 'mediabridge') {
			bridgeSwitchTarget = target ?? { kind: 'browser', id: '' };
			bridgeError = '';
			try {
				await player.setRemote(target);
			} catch (error) {
				bridgeError = error instanceof Error ? error.message : 'Could not switch playback output.';
				toast.error(bridgeError);
			} finally {
				bridgeSwitchTarget = null;
			}
			return;
		}
		// Single cast exit path: never bypass the receiver shutdown via setRemote(null).
		if (target === null && player.remote?.kind === 'cast') {
			await disconnectCast();
			return;
		}
		closeDevicePicker();
		try {
			await player.setRemote(target);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not switch playback target');
		}
	}

	async function pairAndPlay(receiver: CastReceiver) {
		if (!receiver.id || pairingId !== null) return;
		const selectOutput = !radioActive;
		pairingId = receiver.id;
		try {
			const paired = await api.pairCast(receiver.id);
			if (cast) cast = { ...cast, paired: paired.paired };
			if (selectOutput && !radioActive) await chooseRemote({ kind: 'cast', id: paired.id, name: paired.name });
			toast.success(`Paired ${paired.name}`);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not pair this receiver');
		} finally {
			pairingId = null;
		}
	}

	async function disconnectCast() {
		if (disconnectingCast) return;
		disconnectingCast = true;
		try {
			await player.disconnectCast();
		} finally {
			disconnectingCast = false;
			if (player.remote === null) closeDevicePicker();
		}
	}

	function pauseAutoScroll() {
		manualPaused = true;
		if (manualTimer) clearTimeout(manualTimer);
		manualTimer = setTimeout(() => {
			manualPaused = false;
		}, 4000);
	}

	function resyncLyrics() {
		manualPaused = false;
		if (manualTimer) clearTimeout(manualTimer);
		const list = lyricsList;
		const line = list?.querySelector<HTMLElement>(`[data-line="${activeLine}"]`);
		if (list && line) {
			list.scrollTo({
				top: Math.max(0, line.offsetTop - list.clientHeight / 2 + line.clientHeight / 2),
				behavior: 'smooth'
			});
		}
	}

	function openLyricsEdit() {
		lyricsDraft = player.lyrics?.synced || player.lyrics?.plain || '';
		lyricsEdit = true;
	}

	async function saveLyrics() {
		savingLyrics = true;
		const ok = await player.saveLyrics(lyricsDraft);
		savingLyrics = false;
		if (ok) lyricsEdit = false;
	}

	async function saveQueueAsPlaylist() {
		if (!player.queue.length) return;
		savingQueue = true;
		try {
			const name = `Up Next · ${new Date().toLocaleDateString(undefined, {
				month: 'short',
				day: 'numeric'
			})}`;
			const created = await api.createPlaylist({
				name,
				trackIds: player.queue.map((track) => track.id)
			});
			toast.success(`Saved “${created.name}”`);
			await libraryStore.refreshPlaylists();
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save the queue');
		} finally {
			savingQueue = false;
		}
	}

	function dropQueue(index: number) {
		if (dragIndex === null || dragIndex === index) {
			dragIndex = null;
			dragOver = null;
			return;
		}
		player.moveQueue(dragIndex, index);
		dragIndex = null;
		dragOver = null;
	}

	function seekTo(value: number) {
		player.seek(value);
	}

	function toggleExpanded(tab?: SheetTab) {
		if (tab) {
			player.sheetTab = tab;
			player.expanded = true;
			return;
		}
		player.expanded = !player.expanded;
	}

	function setBarVolume(value: number) {
		if (radioActive) radioStore.setVolume(value);
		else player.setVolume(value);
	}

	function toggleBarMute() {
		if (radioActive) radioStore.toggleMute();
		else player.toggleMute();
	}
</script>

<div
	class="playerbar"
	class:expanded={player.expanded}
	class:idle={!player.current && !radioActive}
	class:radio={radioActive}
	class:casting={!radioActive && player.remote !== null}
>
	<p class="sr-only" aria-live="polite">
		{#if radioActive}
			{`Live radio: ${radioStore.current?.name ?? ''}${radioStore.nowPlaying ? ` — ${radioStore.nowPlaying}` : ''}`}
		{:else if player.current}
			{`Now playing ${player.current.title} by ${player.current.artist}`}
		{/if}
	</p>
	<div
		class="playerbarbackdrop"
		style:background-image={barArtwork
			? `url("${barArtwork.replaceAll('"', '%22')}")`
			: 'none'}
	></div>

	<div class="playerbarline">
		<button
			class="iconbtn mobilemenu"
			type="button"
			aria-label="Open navigation"
			onclick={() => ui.openDrawer()}
		>
			<Menu size={18} />
		</button>

		{#if radioActive}
			<button
				class="playerbarcover radiobarcover"
				type="button"
				onclick={() => toggleExpanded()}
				aria-label="Toggle radio details"
				title="Open radio details"
			>
				{#if radioStore.artworkUrl}
					<Cover src={radioStore.artworkUrl} alt="" cls="coverfill" loading="eager" />
				{:else}
					<Radio size={15} aria-hidden="true" />
				{/if}
			</button>
		{:else if player.current}
			<button
				class="playerbarcover"
				type="button"
				onclick={() => toggleExpanded()}
				aria-label="Toggle now playing details"
				title="Open now playing"
			>
				<Cover src={player.current.artworkUrl} alt="" cls="coverfill" loading="eager" />
			</button>
		{/if}

		<div class="playeridentity">
			{#if radioActive}
				<div class="radioidentity">
					<button
						class="playeridentitytext"
						type="button"
						onclick={() => toggleExpanded()}
						aria-label="Toggle radio details"
						style="min-width:0"
					>
						<div class="titleoverflow" title={radioStore.current?.name ?? 'Radio'}>
							<span>{radioStore.current?.name ?? 'Radio'}</span>
						</div>
						<small aria-live="polite" title={radioStore.nowPlaying || 'Live radio'}>
							{radioStore.nowPlaying || 'Live radio'}
						</small>
					</button>
					<span class="radiolive" title="Live radio">LIVE</span>
				</div>
			{:else if player.current}
				<button
					class="playeridentitytext"
					type="button"
					onclick={() => toggleExpanded()}
					oncontextmenu={(event) => player.current && ui.openTrackMenu(player.current, event)}
					aria-label="Toggle now playing details"
					style="min-width:0"
				>
					<div class="titleoverflow" bind:this={titleBox} title={player.current.title}>
						<span
							bind:this={titleSpan}
							class:marquee
							style="--marquee-shift:{shift}px;--marquee-duration:{marqueeDuration}s"
						>
							{player.current.title}
						</span>
					</div>
					<small title={`${player.current.artist} · ${player.current.album}`}>
						{player.current.artist} · {player.current.album}
					</small>
				</button>
			{:else if displayTrack}
				<div class="playeridentitytext">
					<div class="titleoverflow">
						<span>{displayTrack.title}</span>
					</div>
					<small>{displayTrack.artist} · last played</small>
				</div>
			{:else}
				<div class="playeridentitytext">
					<div class="titleoverflow"><span>Nothing playing</span></div>
					<small>Pick something from your library</small>
				</div>
			{/if}
		</div>

		{#if radioActive}
			<div class="playerbartransport" aria-label="Radio playback controls">
				<button
					class="playbtn"
					type="button"
					onclick={() => radioStore.toggle()}
					aria-label={radioStore.playing ? 'Pause radio' : 'Play radio'}
					title={radioStore.playing ? 'Pause radio (Space)' : 'Play radio (Space)'}
				>
					{#if radioStore.playing}<Pause size={16} />{:else}<Play size={16} />{/if}
				</button>
				<button
					class="iconbtn"
					type="button"
					onclick={() => radioStore.stop()}
					aria-label="Stop radio"
					title="Stop radio"
				>
					<Square size={14} />
				</button>
			</div>

			<div class="radiolivehint" aria-hidden="true">
				<Radio size={12} />
				<span>Live stream · can’t be seeked</span>
			</div>
		{:else if player.current}
			<div class="playerbartransport" aria-label="Playback controls">
				<button
					class="iconbtn hasdot"
					class:active={player.shuffle}
					type="button"
					onclick={() => player.toggleShuffle()}
					aria-label="Shuffle"
					aria-pressed={player.shuffle}
					title="Shuffle"
				>
					<Shuffle size={15} />
				</button>
				<button class="iconbtn" type="button" onclick={() => player.previous()} aria-label="Previous track" title="Previous">
					<SkipBack size={16} />
				</button>
				<button
					class="playbtn"
					type="button"
					onclick={() => player.toggle()}
					aria-label={player.playing ? 'Pause' : 'Play'}
					title={player.playing ? 'Pause (Space)' : 'Play (Space)'}
				>
					{#if player.playing}<Pause size={16} />{:else}<Play size={16} />{/if}
				</button>
				<button class="iconbtn" type="button" onclick={() => player.next()} aria-label="Next track" title="Next">
					<SkipForward size={16} />
				</button>
				<button
					class="iconbtn hasdot"
					class:active={player.repeat !== 'off'}
					type="button"
					onclick={() => player.toggleRepeat()}
					aria-label={`Repeat ${player.repeat}`}
					title={`Repeat: ${player.repeat}`}
				>
					{#if player.repeat === 'one'}<Repeat1 size={15} />{:else}<Repeat size={15} />{/if}
				</button>
			</div>

			<div class="playerbarseekwrap">
				<span class="playerclock tabular">{formatTime(player.time)}</span>
				<input
					class="playerbarseek"
					type="range"
					min="0"
					max={seekMax}
					step="0.1"
					value={player.time}
					style="--fill:{player.progress}%"
					oninput={(event) => seekTo(Number(event.currentTarget.value))}
					aria-label="Seek"
				/>
				<button
					class="playerclock end tabular"
					type="button"
					onclick={() => (showRemaining = !showRemaining)}
					title="Toggle remaining time"
					aria-label={showRemaining ? 'Show total duration' : 'Show remaining time'}
				>
					{showRemaining ? `-${formatTime(seekMax - player.time)}` : formatTime(seekMax)}
				</button>
			</div>
		{:else}
			<div class="playerbaridleactions">
				<button class="tonal" type="button" onclick={() => player.resume()}>
					<Play size={14} /> {player.lastTrack ? 'Resume' : 'Resume'}
				</button>
				<button class="filled" type="button" onclick={() => player.playRandom()}>
					<Shuffle size={14} /> Shuffle library
				</button>
			</div>
		{/if}

		<div class="playerbarutility">
			{#if !radioActive && player.current}
				<button
					class="iconbtn"
					class:active={savedForLater}
					type="button"
					onclick={() => void toggleSaveForLater()}
					disabled={savingLater}
					aria-label={savedForLater ? 'Remove from Saved for Later' : 'Save for later'}
					title={savedForLater ? 'Saved for Later (click to remove)' : 'Save for later (manual review playlist)'}
				>
					<Bookmark size={15} fill={savedForLater ? 'currentColor' : 'none'} />
				</button>
			{/if}
			{#if radioActive || player.current}
				<div class="volume-group">
					<button
						class="iconbtn"
						type="button"
						onclick={toggleBarMute}
						aria-label={radioActive
							? barVolume === 0
								? 'Unmute radio'
								: 'Mute radio'
							: player.muted
								? 'Unmute'
								: 'Mute'}
						title={radioActive ? 'Mute radio (M)' : 'Mute (M)'}
					>
						{#if barVolume === 0}<VolumeX size={16} />{:else}<Volume2 size={16} />{/if}
					</button>
					<input
						class="playerbarvolume"
						type="range"
						min="0"
						max="1"
						step="0.01"
						value={barVolume}
						style="--fill:{barVolume * 100}%"
						oninput={(event) => setBarVolume(Number(event.currentTarget.value))}
						aria-label={radioActive ? 'Radio volume' : 'Volume'}
					/>
				</div>
			{/if}

			<div style="position:relative">
				<button
					class="iconbtn"
					class:active={!radioActive && player.remote !== null}
					type="button"
					bind:this={castTrigger}
					onclick={toggleDevicePicker}
					aria-label="Cast and playback devices"
					aria-expanded={deviceOpen}
					title={!radioActive && player.remote ? `Playing on ${player.remote.name}` : 'Cast and playback devices'}
				>
					<Cast size={16} />
				</button>
				{#if deviceOpen}
					<button
						class="popoverbackdrop"
						type="button"
						aria-label="Close device list"
						onclick={closeDevicePicker}
					></button>
					<div class="popover" role="dialog" aria-label="Playback devices" bind:this={popoverEl}>
						{#if !radioActive && player.remote?.kind === 'cast'}
							<div class="castactive">
								<div class="castactivehead">
									<Cast size={15} />
									<span class="castactivename">{castTargetName}</span>
									<span class="badge accent spacer">Casting</span>
								</div>
								<button
									class="castdisconnect"
									type="button"
									bind:this={disconnectBtn}
									onclick={disconnectCast}
									disabled={disconnectingCast || bridgeSwitchTarget !== null}
									aria-busy={disconnectingCast}
								>
									<Power size={14} />
									{disconnectingCast ? 'Disconnecting…' : 'Disconnect Chromecast'}
								</button>
								<p class="castactivenote">
									{player.current
										? 'Stops casting and continues in this browser'
										: 'Ends the Chromecast session'}
								</p>
							</div>
							<div class="popoversep"></div>
						{/if}

						{#if radioActive}
							<p class="caststatus">Pair a Chromecast here for library playback. Live radio plays in this browser.</p>
						{:else}
							<p class="popovertitle">Play on</p>
							<button
								class="popoveritem"
								class:active={player.remote === null}
								type="button"
								aria-pressed={player.remote === null}
								disabled={bridgeSwitchTarget !== null}
								onclick={() => chooseRemote(null)}
							>
								<Monitor size={16} />
								<span>
									This browser
									<small>Local playback</small>
								</span>
								{#if bridgeSwitchTarget?.kind === 'browser'}<span class="spacer" role="status">Switching…</span>{:else if player.remote === null}<span class="badge ok spacer">Selected</span>{/if}
							</button>
							{#each bridgeOptions as client (client.id)}
								{@const selected = player.remote?.kind === 'mediabridge' && player.remote.id === client.id}
								{@const checked = bridgeAvailability[client.id]}
								{@const reachability = checked === 'unknown' ? checked :
									selected && player.bridgeStatus ? (player.bridgeStatus.available ? 'reachable' : 'unavailable') : checked}
								<button class="popoveritem bridge-option" class:active={selected} type="button"
									aria-pressed={selected} disabled={bridgeStatusFailed || reachability !== 'reachable' || bridgeSwitchTarget !== null}
									onclick={() => chooseRemote({ kind: 'mediabridge', id: client.id, name: client.name })}>
									<Monitor size={16} />
									<span class="bridge-name">{client.name}<small>MediaBridge</small></span>
									{#if bridgeSwitchTarget?.kind === 'mediabridge' && bridgeSwitchTarget.id === client.id}
										<span class="spacer" role="status">Switching…</span>
									{:else if selected}
										<span class="badge spacer">{reachability === 'unavailable' ? 'Selected · Unavailable' : reachability === 'unknown' ? 'Selected · Could not check' : 'Selected'}</span>
									{:else if reachability !== 'reachable'}
										<span class="badge spacer">{reachability === 'unavailable' ? 'Unavailable' : reachability === 'unknown' ? 'Could not check' : 'Checking…'}</span>
									{/if}
								</button>
							{/each}
							{#if bridgeStatusLoading && !bridgeOptions.length}
								<p class="caststatus" role="status">Checking MediaBridge…</p>
							{:else if bridgeStatusFailed}
								<p class="caststatus" role="status">Could not refresh MediaBridge endpoints. Retry to check which devices are available.</p>
							{/if}
							{#if !bridgeStatusLoading && (bridgeStatusFailed || bridgeOptions.some((client) => bridgeAvailability[client.id] !== 'reachable') || player.bridgeStatus?.available === false)}
								<button class="textbtn" type="button" onclick={refreshBridgeStatus} disabled={bridgeSwitchTarget !== null}>Retry MediaBridge</button>
							{/if}
							{#if bridgeError}<p class="caststatus" role="alert">{bridgeError}</p>{/if}
						{/if}

						{#if switchableReceivers.length}
							<div class="popoversep"></div>
							<p class="popovertitle">{player.remote?.kind === 'cast' ? 'Switch to' : 'Cast receivers'}</p>
							{#each switchableReceivers as receiver (receiver.id)}
								<button
									class="popoveritem"
									disabled={radioActive || bridgeSwitchTarget !== null}
									type="button"
									onclick={() => chooseRemote({ kind: 'cast', id: receiver.id, name: receiver.name })}
								>
									<Cast size={16} />
									<span>
										{receiver.name}
										<small>Chromecast</small>
									</span>
									{#if bridgeSwitchTarget?.kind === 'cast' && bridgeSwitchTarget.id === receiver.id}<span class="spacer" role="status">Switching…</span>{/if}
								</button>
							{/each}
						{/if}

						{#if detectedReceivers.length}
							<div class="popoversep"></div>
							<p class="popovertitle">Detected receivers</p>
							{#each detectedReceivers as receiver (receiver.id)}
								<button
									class="popoveritem"
									type="button"
									onclick={() => pairAndPlay(receiver)}
									disabled={pairingId !== null || bridgeSwitchTarget !== null}
								>
									<Cast size={16} />
									<span>
										{receiver.name || receiver.model || 'Chromecast'}
										<small>{pairingId === receiver.id ? 'Pairing…' : radioActive || !player.current ? 'Pair' : 'Pair & play'}</small>
									</span>
								</button>
							{/each}
						{/if}

						<div class="popoversep"></div>
						<div class="popoverfooter">
							<button class="textbtn" type="button" onclick={scanCast} disabled={castLoading || pairingId !== null}>
								Scan for Chromecast
							</button>
						</div>
						<p class="caststatus" role="status">
							{#if castLoading}
								Scanning for Chromecast devices…
							{:else if castError}
								{castError}
							{:else if cast && cast.receivers.length === 0}
								No Chromecast devices found on the server’s network.
							{/if}
						</p>
						{#if !radioActive}
							<div class="popoversep"></div>
							<p class="popovertitle">Companion devices</p>
							{#if devicesLoading}
								<p class="muted" style="font-size:10px;padding:4px 8px">Scanning…</p>
							{:else if devices.length}
								{#each devices as device (device.id)}
									<button
										class="popoveritem"
										class:active={player.remote?.kind === 'device' && player.remote.id === device.id}
										type="button"
										disabled={bridgeSwitchTarget !== null}
										onclick={() =>
											chooseRemote({ kind: 'device', id: device.id, name: device.name })}
									>
										<Smartphone size={16} />
										<span>
											{device.name}
											<small>{device.online ? 'Online' : 'Offline'} · {device.kind}</small>
										</span>
										{#if bridgeSwitchTarget?.kind === 'device' && bridgeSwitchTarget.id === device.id}
											<span class="spacer" role="status">Switching…</span>
										{:else}
											<span class="badge {device.online ? 'ok' : ''} spacer">{device.online ? 'Online' : 'Offline'}</span>
										{/if}
									</button>
								{/each}
							{:else}
								<p class="muted" style="font-size:10px;padding:4px 8px">No companion devices registered.</p>
							{/if}
						{/if}
						<div class="popoversep"></div>
						<div class="popoverfooter">
							<a class="textbtn" href="/settings?tab=playback" onclick={() => (deviceOpen = false)}>
								Manage devices
							</a>
						</div>
					</div>
				{/if}
			</div>

			{#if !radioActive && player.current}
				<button
					class="iconbtn"
					class:active={player.current.recognitionStatus !== 'matched'}
					type="button"
					onclick={() => player.current && ui.openRecognize(player.current)}
					aria-label="Match track metadata"
					title={player.current.recognitionStatus === 'matched' ? 'Re-match track metadata' : 'Match track metadata'}
				>
					<Sparkles size={15} />
				</button>

				<button
					class="playercount"
					type="button"
					onclick={() => toggleExpanded('queue')}
					aria-label={`Open queue (${player.queue.length} tracks)`}
					title="Open queue"
				>
					<ListMusic size={13} style="vertical-align:-2px;margin-right:3px" />
					<span class="badge-count tabular">{player.queue.length}</span>
				</button>

				<button
					class="iconbtn"
					type="button"
					onclick={() => player.quit()}
					aria-label="Stop and close track"
					title="Stop & close"
				>
					<X size={16} />
				</button>
			{/if}

			<button
				class="iconbtn"
				type="button"
				onclick={() => toggleExpanded('room')}
				aria-label="Listening room"
				aria-expanded={player.expanded && player.sheetTab === 'room'}
				title="Listening room"
			>
				<Headphones size={16} />
			</button>

			<button
				class="iconbtn playerbarexpand"
				type="button"
				onclick={() => toggleExpanded()}
				aria-label={player.expanded ? 'Collapse now playing' : 'Expand now playing'}
				aria-expanded={player.expanded}
				title={player.expanded ? 'Collapse (L)' : 'Expand (L)'}
			>
				<ChevronDown size={17} />
			</button>
		</div>
	</div>

	<ListeningHost {radioActive} visible={player.expanded && player.sheetTab === 'room'}>
		{#snippet children(roomPanel)}
	<div class="playerbarexpansion">
		<div>
			{#if player.sheetTab === 'room' && (!player.current || radioActive)}
				<section class="npsheet standalone-room" aria-label="Listening room">
					<div class="room-tabpanel">
						<button class="textbtn" type="button" onclick={() => (player.sheetTab = 'lyrics')}>Back to playback</button>
						{@render roomPanel()}
					</div>
				</section>
			{:else if radioActive && radioStore.current}
				{@const station = radioStore.current}
				<div class="npsheet radiosheet">
					<div class="npleft">
						<div class="npart radioartwork">
							{#if radioStore.artworkUrl}
								<Cover src={radioStore.artworkUrl} alt="" cls="coverfill" loading="eager" />
							{:else}
								<Radio size={46} aria-hidden="true" />
							{/if}
						</div>
						<div class="nptitledetails" style="min-width:0">
							<span class="eyebrow">LIVE RADIO</span>
							<h2 class="nptitle">{station.name}</h2>
							<p class="radionpmeta" aria-live="polite">
								{radioStore.nowPlaying || 'Live radio'}
							</p>
							<div class="npmeta">
								{#if station.genre}
									<span class="pill accent">{station.genre}</span>
								{/if}
								<a href="/radio" onclick={() => (player.expanded = false)}>Open Radio page</a>
							</div>
						</div>
					</div>

					<div class="npright">
						<div class="radiopanel">
							<div class="radiopaneltitle">
								<span class="radiopulsedot" aria-hidden="true"></span>
								<span>Live stream</span>
							</div>
							<p class="radiopanelcopy">
								Live streams can’t be seeked — you’re hearing the broadcast as it happens.
							</p>
							<div class="npactions">
								<button
									class="filled"
									type="button"
									onclick={() => radioStore.toggle()}
									aria-label={radioStore.playing ? 'Pause radio' : 'Play radio'}
									title={radioStore.playing ? 'Pause radio (Space)' : 'Play radio (Space)'}
								>
									{#if radioStore.playing}<Pause size={14} /> Pause{:else}<Play size={14} /> Play{/if}
								</button>
								<button
									class="outlined"
									type="button"
									onclick={() => radioStore.stop()}
									aria-label="Stop radio"
									title="Stop radio"
								>
									<Square size={13} /> Stop
								</button>
							</div>
							<label class="expandedvolume radioexpandedvolume">
								{#if barVolume === 0}<VolumeX size={15} />{:else}<Volume2 size={15} />{/if}
								<input
									type="range"
									min="0"
									max="1"
									step="0.01"
									value={barVolume}
									style="--fill:{barVolume * 100}%"
									oninput={(event) => radioStore.setVolume(Number(event.currentTarget.value))}
									aria-label="Radio volume"
								/>
							</label>
							{#if radioStore.playError}
								<p class="formerror" role="alert" style="font-size:10.5px;margin:0">
									{radioStore.playError}
								</p>
							{/if}
							<p class="radiopanelfoot">Stopping returns the bar to your local track.</p>
						</div>
					</div>
				</div>
			{:else if player.current}
				<div class="npsheet">
					<div class="npleft">
						<button
							class="npart"
							type="button"
							onclick={() => (lightbox = true)}
							aria-label="View full artwork"
							title="View artwork"
						>
							<Cover src={npArtwork} alt="" cls="coverfill" loading="eager" />
						</button>
						<div
							class="nptitledetails"
							role="group"
							aria-label="Track details"
							style="min-width:0"
							oncontextmenu={(event) => player.current && ui.openTrackMenu(player.current, event)}
						>
							{#if player.remote?.kind === 'cast'}
								<div class="castline">
									<Cast size={12} />
									<span>Casting to {player.remote?.name}</span>
								</div>
							{/if}
							<h2 class="nptitle">{npTitle}</h2>
							<div class="npmeta">
								<a
									href={`/library?tab=artists&artist=${encodeURIComponent(npArtist)}`}
									onclick={() => (player.expanded = false)}
								>
									{npArtist}
								</a>
								<span>·</span>
								<a
									href={`/library?tab=albums&album=${encodeURIComponent(npAlbum)}`}
									onclick={() => (player.expanded = false)}
								>
									{npAlbum}
								</a>
								{#if player.current.year}<span>{player.current.year}</span>{/if}
							</div>
							<div style="margin-top:7px">
								<span class="pill accent formatpill" title="Audio format">{formatBadge}</span>
							</div>
						</div>
						<div class="npactions">
							<button
								class={savedForLater ? 'tonal' : 'outlined'}
								type="button"
								onclick={() => void toggleSaveForLater()}
								disabled={savingLater}
								title="Add or remove this track from the Saved for Later review playlist"
							>
								<Bookmark size={14} fill={savedForLater ? 'currentColor' : 'none'} />
								{savedForLater ? 'Saved for later' : 'Save for later'}
							</button>
							<button
								class="outlined"
								type="button"
								onclick={() => player.current && ui.openEdit(player.current)}
								title="Edit track metadata & tags"
							>
								<Pencil size={14} /> Edit metadata
							</button>
							<button
								class="outlined"
								type="button"
								onclick={() => player.current && ui.openRecognize(player.current)}
							>
								<Sparkles size={14} /> Match track
							</button>
							<button class="outlined" type="button" onclick={() => (addOpen = true)}>
								<ListPlus size={14} /> Add to playlist
							</button>
							<button
								class="outlined"
								type="button"
								onclick={() => toggleDevicePicker()}
								title="Choose playback device"
							>
								<Cast size={14} /> {player.remote ? player.remote.name : 'This browser'}
							</button>
							<button
								class="iconbtn"
								type="button"
								onclick={(event) => player.current && ui.openTrackMenu(player.current, event)}
								aria-label="More track actions"
								title="More track actions"
							>
								<MoreHorizontal size={16} />
							</button>
							<button
								class="iconbtn"
								type="button"
								onclick={() => player.quit()}
								aria-label="Stop and close track"
								title="Stop & close"
							>
								<X size={16} />
							</button>
						</div>
						{#if player.error}
							<p class="formerror" role="alert" style="font-size:10.5px;margin:0">{player.error}</p>
						{/if}
						<label class="expandedvolume">
							<Volume2 size={15} />
							<input
								type="range"
								min="0"
								max="1"
								step="0.01"
								value={player.muted ? 0 : player.volume}
								style="--fill:{(player.muted ? 0 : player.volume) * 100}%"
								oninput={(event) => player.setVolume(Number(event.currentTarget.value))}
								aria-label="Volume"
							/>
						</label>
					</div>

					<div class="npright">
						<div class="nptabs" role="tablist" aria-label="Now playing panels">
							<button
								class="nptab"
								class:active={player.sheetTab === 'lyrics'}
								type="button"
								role="tab"
								aria-selected={player.sheetTab === 'lyrics'}
								onclick={() => (player.sheetTab = 'lyrics')}
							>
								Lyrics
							</button>
							<button
								class="nptab"
								class:active={player.sheetTab === 'queue'}
								type="button"
								role="tab"
								aria-selected={player.sheetTab === 'queue'}
								onclick={() => (player.sheetTab = 'queue')}
							>
								Up Next ({player.queue.length})
							</button>
							<button
								class="nptab"
								class:active={player.sheetTab === 'room'}
								aria-controls="listening-room-panel"
								type="button"
								role="tab"
								aria-selected={player.sheetTab === 'room'}
								onclick={() => (player.sheetTab = 'room')}
							>
								Room
							</button>
							<span class="nptabspacer"></span>
							{#if player.sheetTab === 'lyrics'}
								{#if lyricsSourceLabel}
									<span class="lyricssourcebadge" title={`Current lyrics source: ${lyricsSourceLabel}`}>
										{lyricsSourceLabel}
									</span>
								{/if}
								<select
									class="lyricssource"
									aria-label="Lyrics download source"
									title="Choose where to download lyrics from"
									bind:value={lyricsSourceChoice}
									disabled={player.lyricsLoading}
								>
									<option value="auto">Auto</option>
									<option value="lrclib">LRCLIB</option>
									<option value="netease">NetEase (JP)</option>
									<option value="lyricsify">Lyricsify</option>
									<option value="spotify">Spotify</option>
								</select>
								<button
									class="textbtn"
									type="button"
									onclick={() => player.refreshLyrics(lyricsSourceChoice)}
									disabled={player.lyricsLoading}
									title="Redownload lyrics from selected source"
								>
									<RefreshCw size={13} class={player.lyricsLoading ? 'spin' : ''} /> Redownload
								</button>
								<button
									class="textbtn"
									type="button"
									onclick={openLyricsSearch}
									title="Search lyrics manually by text"
								>
									<Search size={13} /> Search
								</button>
								<button class="textbtn" type="button" onclick={openLyricsEdit} title="Edit lyrics">
									<Pencil size={13} /> Edit
								</button>
							{/if}
						</div>

						{#if player.sheetTab === 'room'}
							<div id="listening-room-panel" class="room-tabpanel" role="tabpanel" aria-label="Room">
								{@render roomPanel()}
							</div>
						{:else if player.sheetTab === 'lyrics'}
							{#if player.lyricsVariants.length > 1}
								<div class="lyricstabs" role="tablist" aria-label="Lyrics language">
									{#each player.lyricsVariants as variant (variant.id)}
										<button
											class="lyricstab"
											class:active={player.activeLyricsVariant?.id === variant.id}
											type="button"
											role="tab"
											aria-selected={player.activeLyricsVariant?.id === variant.id}
											onclick={() => void player.selectLyricsVariant(variant.id)}
										>
											{variant.label}
											{#if ((variant.kind === 'romaji' && player.romajiLoading) || (variant.kind === 'english' && player.englishLoading)) && player.activeLyricsVariant?.id === variant.id}
												<span class="romajispin" aria-hidden="true"></span>
											{/if}
										</button>
									{/each}
									<span class="nptabspacer"></span>
									<button
										class="lyricstab"
										class:active={splitLyrics}
										type="button"
										onclick={() => (splitLyrics = !splitLyrics)}
										title="Show two languages side by side"
										aria-pressed={splitLyrics}
									>
										<Columns2 size={11} /> Split
									</button>
									{#if splitLyrics && secondaryCandidates.length}
										<select
											class="lyricssource"
											aria-label="Second lyrics language"
											title="Choose second language for side-by-side view"
											value={effectiveSplitVariantId ?? ''}
											onchange={(event) => (splitVariantId = event.currentTarget.value)}
										>
											{#each secondaryCandidates as candidate (candidate.id)}
												<option value={candidate.id}>{candidate.label}</option>
											{/each}
										</select>
									{/if}
								</div>
							{/if}
							{#if player.lyricsLoading}
								<div class="loadingline">Loading lyrics…</div>
							{:else if player.romajiLoading && player.activeLyricsVariant?.kind === 'romaji'}
								<div class="loadingline">Generating Romaji…</div>
							{:else if player.englishLoading && player.activeLyricsVariant?.kind === 'english'}
								<div class="loadingline">Translating to English…</div>
							{:else if player.lyricsLines.length}
								<div
									class="lyricslist"
									class:split={splitLyrics && Boolean(effectiveSplitVariant)}
									bind:this={lyricsList}
									onwheel={pauseAutoScroll}
									ontouchmove={pauseAutoScroll}
									role="group"
									aria-label="Synced lyrics"
								>
									{#if splitLyrics && effectiveSplitVariant}
										<div class="lyricssplithead">
											<span>{player.activeLyricsVariant?.label ?? 'Original'}</span>
											<span>
												{effectiveSplitVariant.label}
												{#if splitSecondaryLoading}
													<span class="romajispin" aria-hidden="true" style="display:inline-block;margin-left:5px"></span>
												{/if}
											</span>
										</div>
										{#each player.lyricsLines as line, index (index)}
											<button
												class="lyricline splitrow"
												class:active={index === activeLine}
												class:past={index < activeLine}
												type="button"
												data-line={index}
												onclick={() => seekTo(line.time)}
												title={`Seek to ${formatTime(line.time)}`}
											>
												<span class="splitcol">{line.text}</span>
												<span class="splitcol secondary">
													{#if splitLyricsLines[index]?.text}
														{splitLyricsLines[index].text}
													{:else if splitSecondaryLoading}
														…
													{:else}
														&nbsp;
													{/if}
												</span>
											</button>
										{/each}
									{:else}
										{#each player.lyricsLines as line, index (index)}
											<button
												class="lyricline"
												class:active={index === activeLine}
												class:past={index < activeLine}
												type="button"
												data-line={index}
												onclick={() => seekTo(line.time)}
												title={`Seek to ${formatTime(line.time)}`}
											>
												{line.text}
											</button>
										{/each}
									{/if}
								</div>
								{#if manualPaused}
									<button class="tonal" type="button" onclick={resyncLyrics} style="align-self:flex-start">
										<Music2 size={13} /> Sync to current
									</button>
								{/if}
							{:else if player.lyricsPlain}
								{#if splitLyrics && effectiveSplitVariant}
									<div class="lyricssplitplain">
										<div class="lyricsplaincol">
											<div class="lyricssplitcoltitle">{player.activeLyricsVariant?.label ?? 'Original'}</div>
											<div class="lyricsplain">{player.lyricsPlain}</div>
										</div>
										<div class="lyricsplaincol">
											<div class="lyricssplitcoltitle">{effectiveSplitVariant.label}</div>
											{#if splitSecondaryLoading}
												<div class="loadingline">Loading {effectiveSplitVariant.label}…</div>
											{:else}
												<div class="lyricsplain">{splitLyricsPlain ?? ''}</div>
											{/if}
										</div>
									</div>
								{:else}
									<div class="lyricsplain">{player.lyricsPlain}</div>
								{/if}
							{:else}
								<div class="lyricsempty">
									<Music2 size={22} />
									<span>No lyrics embedded or matched</span>
									<div class="actions">
										<select
											class="lyricssource"
											aria-label="Lyrics download source"
											bind:value={lyricsSourceChoice}
											disabled={player.lyricsLoading}
										>
											<option value="auto">Auto (LRCLIB → NetEase → Lyricsify → Spotify)</option>
											<option value="lrclib">LRCLIB</option>
											<option value="netease">NetEase (JP/Asian)</option>
											<option value="lyricsify">Lyricsify</option>
											<option value="spotify">Spotify</option>
										</select>
										<button
											class="tonal"
											type="button"
											onclick={() => player.refreshLyrics(lyricsSourceChoice)}
											disabled={player.lyricsLoading}
										>
											<RefreshCw size={13} /> Auto-match
										</button>
										<button class="outlined" type="button" onclick={openLyricsSearch}>
											<Search size={13} /> Search manually
										</button>
										<button class="outlined" type="button" onclick={openLyricsEdit}>
											<Pencil size={13} /> Paste lyrics
										</button>
									</div>
								</div>
							{/if}
						{:else}
							<div class="queueplayer">
								<label>
									<input
										type="checkbox"
										checked={player.autoAdvance}
										onchange={(event) => (player.autoAdvance = event.currentTarget.checked)}
									/>
									Auto-advance
								</label>
								<label title="Add tracks with the same genre near the end of the queue">
									<input
										type="checkbox"
										checked={player.autoQueue}
										onchange={(event) => player.setAutoQueue(event.currentTarget.checked)}
									/>
									Auto-queue
								</label>
								<span class="muted">{player.upcomingCount} queued</span>
								<div class="actions" style="margin-left:auto">
									<button
										class="textbtn"
										type="button"
										onclick={saveQueueAsPlaylist}
										disabled={savingQueue || !player.queue.length}
									>
										<Save size={13} /> Save as playlist
									</button>
									<button
										class="textbtn"
										type="button"
										onclick={() => player.shuffleQueue()}
										disabled={player.queue.length < 2}
										title="Shuffle the upcoming queue"
									>
										<Shuffle size={13} /> Shuffle queue
									</button>
									<button
										class="textbtn"
										type="button"
										onclick={() => player.clearUpNext()}
										disabled={player.upcomingCount === 0}
									>
										<X size={13} /> Clear
									</button>
								</div>
							</div>

							{#if player.queue.length}
								<ul class="queueitems" aria-label="Playback queue">
									{#each player.queue as track, index (track.id + '-' + index)}
										<li
											class="queueitem"
											class:current={index === player.index}
											class:dragging={dragIndex === index}
											class:dragover={dragOver === index}
											draggable="true"
											ondragstart={() => (dragIndex = index)}
											ondragover={(event) => {
												event.preventDefault();
												dragOver = index;
											}}
											ondrop={(event) => {
												event.preventDefault();
												dropQueue(index);
											}}
											ondragend={() => {
												dragIndex = null;
												dragOver = null;
											}}
											oncontextmenu={(event) => ui.openTrackMenu(track, event)}
										>
											<span class="queuegrip" aria-hidden="true" title="Drag to reorder">
												<GripVertical size={14} />
											</span>
											<span class="queueindex tabular">{index + 1}</span>
											<Cover src={track.artworkUrl} alt="" />
											<span class="queueitemtext">
												<strong>{track.title}</strong>
												<small>{track.artist} · {formatTime(track.durationSecs)}</small>
											</span>
											<button
												class="iconbtn"
												type="button"
												onclick={() => player.playQueueItem(index)}
												aria-label={`Play ${track.title}`}
												title="Play"
											>
												<Play size={13} />
											</button>
											<button
												class="iconbtn"
												type="button"
												onclick={() => player.removeFromQueue(index)}
												aria-label={`Remove ${track.title} from queue`}
												title="Remove"
											>
												<X size={13} />
											</button>
										</li>
									{/each}
								</ul>
							{:else}
								<div class="lyricsempty">
									<ListMusic size={22} />
									<span>The queue is empty</span>
									<button class="tonal emptyroom" type="button" onclick={() => (player.sheetTab = 'room')}>
										<Headphones size={14} /> Open listening room
									</button>
								</div>
							{/if}
						{/if}
					</div>
				</div>
			{:else}
				<div class="npsheet" style="grid-template-columns:minmax(0,1fr)">
					<div class="lyricsempty" style="min-height:120px">
						<img src={logo} alt="" width="42" height="42" />
						<strong style="color:var(--text);font-size:14px">Nothing playing yet</strong>
						<span>Pick a track from the library or resume your last listen.</span>
						<div class="actions">
							<button class="filled" type="button" onclick={() => player.resume()}>
								<Play size={14} /> Resume
							</button>
							<button class="outlined" type="button" onclick={() => player.playRandom()}>
								<Shuffle size={14} /> Shuffle library
							</button>
						</div>
					</div>
				</div>
			{/if}
		</div>
	</div>
		{/snippet}
	</ListeningHost>
</div>

{#if lightbox && npArtwork}
	<div class="modal-layer" role="presentation">
		<button class="modal-scrim" type="button" aria-label="Close artwork" onclick={() => (lightbox = false)}></button>
		<img
			class="lightboxart"
			src={npArtwork}
			alt={`${npAlbum || 'Album'} artwork`}
		/>
	</div>
{/if}

<Modal open={lyricsEdit} title="Edit lyrics" wide onclose={() => (lyricsEdit = false)}>
	<div class="modalbody">
		<p class="muted" style="font-size:10.5px;margin-bottom:8px">
			Paste synced LRC (with [mm:ss.xx] timestamps) or plain lyrics. Hitori detects the format.
		</p>
		<textarea bind:value={lyricsDraft} rows="14" placeholder="[00:12.00] First line…"></textarea>
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (lyricsEdit = false)}>Cancel</button>
			<button class="filled" type="button" onclick={saveLyrics} disabled={savingLyrics}>
				<Save size={14} /> {savingLyrics ? 'Saving…' : 'Save lyrics'}
			</button>
		</div>
	</div>
</Modal>

<Modal open={lyricsSearchOpen} title="Search lyrics manually" wide onclose={() => (lyricsSearchOpen = false)}>
	<div class="modalbody">
		<form
			class="lyrsearchbar"
			onsubmit={(event) => {
				event.preventDefault();
				void runLyricsSearch();
			}}
		>
			<input
				type="search"
				bind:value={lyricsSearchQuery}
				placeholder="Song title, artist, Japanese or romaji title…"
				aria-label="Search lyrics"
			/>
			<select
				class="lyricssource"
				bind:value={lyricsSearchSource}
				aria-label="Lyrics provider"
				onchange={() => {
					if (lyricsSearchQuery.trim()) void runLyricsSearch();
				}}
			>
				<option value="all">All providers</option>
				<option value="lrclib">LRCLIB</option>
				<option value="netease">NetEase (JP)</option>
				<option value="lyricsify">Lyricsify</option>
			</select>
			<button class="filled" type="submit" disabled={lyricsSearchLoading || !lyricsSearchQuery.trim()}>
				<Search size={13} /> {lyricsSearchLoading ? 'Searching…' : 'Search'}
			</button>
		</form>

		{#if lyricsSearchError}
			<p class="formerror" role="alert">{lyricsSearchError}</p>
		{/if}

		{#if lyricsSearchLoading}
			<div class="loadingline" style="padding:20px 0">Searching lyrics providers…</div>
		{:else if lyricsSearchResults.length}
			<div class="lyrsearchlist">
				{#each lyricsSearchResults as item (item.id)}
					<div class="lyrsearchcard">
						<div class="lyrsearchhead">
							<div class="lyrsearchmeta">
								<strong>{item.title || 'Untitled'}</strong>
								<small>
									{item.artist || 'Unknown artist'}
									{#if item.album} · {item.album}{/if}
									{#if item.durationSecs} · {formatTime(item.durationSecs)}{/if}
								</small>
							</div>
							<div class="lyrsearchbadges">
								<span class="pill" class:accent={item.hasSynced}>
									{item.hasSynced ? 'Synced' : 'Plain'}
								</span>
								<span class="badge">{item.source}</span>
							</div>
						</div>
						<p class="lyrsearchsnip">{lyricsSnippet(item)}</p>
						{#if lyricsPreviewId === item.id}
							<pre class="lyrsearchpreview">{item.synced || item.plain || ''}</pre>
						{/if}
						<div class="lyrsearchfoot">
							<button
								class="textbtn"
								type="button"
								onclick={() => (lyricsPreviewId = lyricsPreviewId === item.id ? null : item.id)}
							>
								{lyricsPreviewId === item.id ? 'Hide preview' : 'Preview full'}
							</button>
							<button
								class="tonal"
								type="button"
								disabled={applyingLyricsId !== null}
								onclick={() => void pickSearchLyrics(item)}
							>
								{applyingLyricsId === item.id ? 'Applying…' : 'Use these lyrics'}
							</button>
						</div>
					</div>
				{/each}
			</div>
		{:else}
			<div class="loadingline" style="padding:18px 0">
				No matches yet — try simplifying the title, removing version tags, or searching in Japanese/romaji.
			</div>
		{/if}
	</div>
</Modal>

<AddToPlaylistModal
	open={addOpen}
	trackIds={player.current ? [player.current.id] : []}
	onclose={() => (addOpen = false)}
/>

<style>
	.bridge-option .bridge-name { flex: 1; min-width: 0; overflow-wrap: anywhere; }
	.bridge-option .badge { max-width: 45%; white-space: normal; text-align: end; }

	.npsheet.standalone-room { grid-template-columns: minmax(0, 1fr); }
	.room-tabpanel { min-height: 0; overflow: auto; padding: 8px; border-radius: 10px; background: var(--md-sys-color-surface-container-high, #211c2b); }
	@media (max-width: 600px) {
		.nptabs .nptab { min-height: 44px; }
		.nptabs .textbtn { min-height: 44px; }
	}
	@media (max-width: 480px) {
		.nptabspacer { flex-basis: 100%; }
	}
	.emptyroom { min-height: 44px; }

	.caststatus {
		padding: 4px 8px;
		font-size: 11px;
		color: var(--muted);
	}

	.caststatus:empty {
		padding: 0;
		margin: 0;
	}

	.castactive {
		padding: 10px;
		border-radius: 10px;
		background: color-mix(in srgb, var(--accent) 10%, var(--surface-high));
		border: 1px solid color-mix(in srgb, var(--accent) 28%, transparent);
	}

	.castactivehead {
		display: flex;
		align-items: center;
		gap: 7px;
		color: var(--accent);
	}

	.castactivehead .spacer {
		margin-left: auto;
	}

	.castactivename {
		min-width: 0;
		overflow: hidden;
		white-space: nowrap;
		text-overflow: ellipsis;
		color: var(--text);
		font-size: 12px;
		font-weight: 600;
	}

	.castdisconnect {
		display: flex;
		align-items: center;
		justify-content: center;
		gap: 6px;
		width: 100%;
		min-height: 34px;
		margin-top: 9px;
		border-radius: 8px;
		background: color-mix(in srgb, var(--danger) 15%, transparent);
		border: 1px solid color-mix(in srgb, var(--danger) 38%, transparent);
		color: var(--danger);
		font-weight: 600;
	}

	.castdisconnect:hover:not(:disabled) {
		background: color-mix(in srgb, var(--danger) 22%, transparent);
		border-color: color-mix(in srgb, var(--danger) 55%, transparent);
	}

	.castdisconnect:disabled {
		opacity: 0.78;
		cursor: progress;
	}

	:global([data-theme='light']) .castdisconnect {
		color: color-mix(in srgb, var(--danger) 60%, var(--text));
	}

	.castactivenote {
		margin: 7px 0 0;
		color: var(--muted);
		font-size: 10px;
		line-height: 1.35;
		text-align: center;
	}

	.castline {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		align-self: flex-start;
		padding: 2px 9px;
		margin-bottom: 2px;
		border: 1px solid color-mix(in srgb, var(--accent) 32%, transparent);
		border-radius: 999px;
		background: color-mix(in srgb, var(--accent) 12%, transparent);
		color: var(--accent);
		font-size: 9.5px;
		font-weight: 650;
		letter-spacing: 0.01em;
		line-height: 1.6;
	}

	.castline span {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.lyricstabs {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px;
	}

	.lyricstab {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 4px 10px;
		border: 1px solid color-mix(in srgb, var(--line) 75%, transparent);
		border-radius: 999px;
		color: var(--muted);
		font-size: 10px;
		font-weight: 600;
		line-height: 1.5;
	}

	.lyricstab:hover {
		color: var(--text);
		border-color: color-mix(in srgb, var(--text) 20%, transparent);
	}

	.lyricstab.active {
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		border-color: color-mix(in srgb, var(--accent) 35%, transparent);
		color: var(--accent);
	}

	.lyricssourcebadge {
		display: inline-flex;
		align-items: center;
		padding: 2px 7px;
		border-radius: 999px;
		background: color-mix(in srgb, var(--text) 7%, transparent);
		border: 1px solid color-mix(in srgb, var(--line) 80%, transparent);
		color: var(--muted);
		font-size: 9.5px;
		font-weight: 600;
		letter-spacing: 0.2px;
	}

	.lyricssource {
		height: 24px;
		padding: 0 7px;
		border-radius: 7px;
		border: 1px solid color-mix(in srgb, var(--line) 85%, transparent);
		background: color-mix(in srgb, var(--surface) 90%, var(--text) 6%);
		color: var(--text);
		font-size: 10.5px;
		font-weight: 500;
		cursor: pointer;
	}

	.lyricssource:focus-visible {
		outline: 1.5px solid var(--accent);
		outline-offset: 1px;
	}

	.lyricssource:disabled {
		opacity: 0.55;
		cursor: default;
	}

	.lyricssplithead {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 14px;
		padding: 0 4px 6px;
		margin-bottom: 4px;
		border-bottom: 1px solid color-mix(in srgb, var(--line) 65%, transparent);
		font-size: 10px;
		font-weight: 700;
		letter-spacing: 0.4px;
		text-transform: uppercase;
		color: var(--muted);
		position: sticky;
		top: 0;
		background: var(--bg);
		z-index: 1;
	}

	.lyricline.splitrow {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 14px;
		width: 100%;
		text-align: left;
		align-items: start;
	}

	.splitcol {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.splitcol.secondary {
		opacity: 0.88;
		border-left: 1px solid color-mix(in srgb, var(--line) 55%, transparent);
		padding-left: 12px;
	}

	.lyricssplitplain {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 16px;
		overflow: auto;
		min-height: 0;
		flex: 1;
	}

	.lyricsplaincol {
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	.lyricssplitcoltitle {
		font-size: 10px;
		font-weight: 700;
		letter-spacing: 0.4px;
		text-transform: uppercase;
		color: var(--muted);
	}

	.lyrsearchbar {
		display: flex;
		gap: 8px;
		align-items: center;
		margin-bottom: 12px;
	}

	.lyrsearchbar input {
		flex: 1;
		min-width: 0;
	}

	.lyrsearchbar .lyricssource {
		height: 34px;
	}

	.lyrsearchlist {
		display: flex;
		flex-direction: column;
		gap: 8px;
		max-height: 55vh;
		overflow: auto;
		padding-right: 4px;
	}

	.lyrsearchcard {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 10px 12px;
		border-radius: 10px;
		border: 1px solid var(--line);
		background: color-mix(in srgb, var(--text) 3%, transparent);
	}

	.lyrsearchhead {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: 10px;
	}

	.lyrsearchmeta {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.lyrsearchmeta strong {
		font-size: 12px;
		overflow-wrap: anywhere;
	}

	.lyrsearchmeta small {
		font-size: 10.5px;
		color: var(--muted);
	}

	.lyrsearchbadges {
		display: flex;
		align-items: center;
		gap: 6px;
		flex: none;
	}

	.lyrsearchsnip {
		margin: 0;
		font-size: 10.5px;
		color: var(--muted);
		overflow: hidden;
		text-overflow: ellipsis;
		display: -webkit-box;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
	}

	.lyrsearchpreview {
		margin: 4px 0 0;
		padding: 8px 10px;
		max-height: 180px;
		overflow: auto;
		border-radius: 8px;
		background: color-mix(in srgb, var(--surface) 80%, #000 20%);
		font-family: inherit;
		font-size: 10.5px;
		line-height: 1.5;
		white-space: pre-wrap;
	}

	.lyrsearchfoot {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}

	.romajispin {
		width: 9px;
		height: 9px;
		border: 1.5px solid color-mix(in srgb, var(--accent) 25%, transparent);
		border-top-color: var(--accent);
		border-radius: 50%;
		animation: romajispin 0.8s linear infinite;
	}

	@keyframes romajispin {
		to {
			transform: rotate(360deg);
		}
	}

	.radiobarcover {
		display: grid;
		place-items: center;
		padding: 0;
		color: var(--accent);
	}

	.radioidentity {
		display: flex;
		align-items: center;
		gap: 6px;
		min-width: 0;
		flex: 1;
	}

	.radiolive {
		flex: none;
		display: inline-flex;
		align-items: center;
		padding: 1px 6px;
		border: 1px solid color-mix(in srgb, var(--danger) 45%, transparent);
		border-radius: 999px;
		background: color-mix(in srgb, var(--danger) 16%, transparent);
		color: var(--danger);
		font-size: 8.5px;
		font-weight: 750;
		letter-spacing: 0.8px;
		line-height: 1.5;
	}

	.radiolivehint {
		display: flex;
		align-items: center;
		gap: 6px;
		flex: 1;
		min-width: 0;
		color: var(--muted);
		font-size: 10px;
		white-space: nowrap;
		overflow: hidden;
	}

	.radiolivehint span {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.radiosheet {
		align-items: start;
	}

	.radioartwork {
		display: grid;
		place-items: center;
		color: color-mix(in srgb, var(--accent) 72%, var(--muted));
	}

	.radionpmeta {
		margin: 2px 0 0;
		font-size: 12.5px;
		color: var(--text);
		overflow-wrap: anywhere;
	}

	.radiopanel {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding: 14px 16px;
		border: 1px solid var(--line);
		border-radius: 14px;
		background: color-mix(in srgb, var(--text) 4%, transparent);
	}

	.radiopaneltitle {
		display: flex;
		align-items: center;
		gap: 7px;
		font-size: 11px;
		font-weight: 650;
		letter-spacing: 0.2px;
	}

	.radiopulsedot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		background: var(--danger);
		box-shadow: 0 0 0 3px color-mix(in srgb, var(--danger) 22%, transparent);
	}

	.radiopanelcopy {
		margin: 0;
		font-size: 11px;
		line-height: 1.55;
		color: var(--muted);
	}

	.radioexpandedvolume {
		margin: 0;
	}

	.radiopanelfoot {
		margin: 0;
		font-size: 10px;
		color: var(--muted);
	}

	@media (max-width: 600px) {
		.radiolivehint {
			display: none;
		}
	}
</style>
