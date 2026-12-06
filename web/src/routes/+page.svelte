<script lang="ts">
	import { onMount } from 'svelte';
	import {
		Clock,
		Disc3,
		Library as LibraryIcon,
		ListPlus,
		MoreVertical,
		Play,
		RefreshCw,
		Shuffle,
		Sparkles,
		Users
	} from 'lucide-svelte';
	import { goto } from '$app/navigation';
	import {
		api,
		type Album,
		type LibraryStatus,
		type RecommendationStatus,
		type RecommendedPlaylistSummary,
		type Stats,
		type Track
	} from '$lib/stores/api';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatCount, formatDurationLong, formatTime } from '$lib/format';
	import Cover from '$lib/components/Cover.svelte';
	import PlaylistCover from '$lib/components/PlaylistCover.svelte';
	import AutomaticPlaylistModal from '$lib/components/AutomaticPlaylistModal.svelte';

	let status = $state<LibraryStatus | null>(null);
	let albums = $state<Album[]>([]);
	let recent = $state<Track[]>([]);
	let stats = $state<Stats | null>(null);
	let recStatus = $state<RecommendationStatus | null>(null);
	let autoPlaylists = $state<RecommendedPlaylistSummary[]>([]);
	let recommendedTracks = $state<Track[]>([]);
	let suggestedPool = $state<Track[]>([]);
	let suggestionIndex = $state(0);
	let selectedPlaylist = $state<RecommendedPlaylistSummary | null>(null);
	let loading = $state(true);
	let scanning = $state(false);
	let refreshingRecs = $state(false);

	const tz = () => new Date().getTimezoneOffset();

	const suggestedTrack = $derived(
		suggestedPool.length ? suggestedPool[suggestionIndex % suggestedPool.length] : null
	);
	const banner = $derived(
		suggestedTrack?.artworkUrl ||
			appearanceStore.value.bannerUrl ||
			albums[0]?.artworkUrl ||
			recent[0]?.artworkUrl ||
			''
	);
	const featuredAlbum = $derived(albums[0] ?? null);
	const heroAlbum = $derived(suggestedTrack ? null : featuredAlbum);
	const recentlyPlayed = $derived(recent.filter((track) => track.lastPlayedAt).slice(0, 12));
	const isEmpty = $derived(!loading && (status?.tracks ?? 0) === 0);

	onMount(() => {
		void loadAll();
	});

	let lastDataVersion = ui.dataVersion;

	// Edits, recognition matches, artwork refreshes and finished downloads all
	// bump the shared version; refresh the overview without a loading flash.
	$effect(() => {
		const version = ui.dataVersion;
		if (version === lastDataVersion) return;
		lastDataVersion = version;
		void loadAll(false);
	});

	async function loadAll(showLoading = true) {
		if (showLoading) loading = true;
		try {
			const [statusResult, albumResult, recentResult, recResult] = await Promise.all([
				api.library(),
				api.albums({ sort: 'added_desc' }),
				api.tracks({ sort: 'last_played_desc', limit: 14 }),
				api.recommendations().catch(() => null)
			]);
			status = statusResult;
			albums = albumResult.albums;
			recent = recentResult.tracks;
			libraryStore.status = statusResult;
			if (recResult) {
				recStatus = recResult.status;
				autoPlaylists = recResult.playlists;
				recommendedTracks = recResult.recommendedTracks;
				if (!suggestedPool.length && recResult.recommendedTracks.length) {
					suggestedPool = recResult.recommendedTracks;
					suggestionIndex = 0;
				}
			}
			if (!suggestedPool.length) void loadSuggestions();
			try {
				stats = await api.stats('all', tz());
			} catch {
				stats = null;
			}
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not load the overview');
		} finally {
			loading = false;
		}
	}

	async function loadSuggestions() {
		try {
			const result = await api.tracks({ sort: 'random', limit: 16 });
			suggestedPool = result.tracks;
			suggestionIndex = 0;
		} catch {
			// The hero falls back to the featured album.
		}
	}

	function nextSuggestion() {
		if (!suggestedPool.length) {
			void loadSuggestions();
			return;
		}
		if (suggestionIndex + 1 < suggestedPool.length) suggestionIndex += 1;
		else void loadSuggestions();
	}

	async function refreshRecommendations() {
		if (refreshingRecs) return;
		refreshingRecs = true;
		try {
			await api.refreshRecommendations();
			toast.push('Refreshing recommendations in the background…');
			await new Promise((resolve) => setTimeout(resolve, 1800));
			const recResult = await api.recommendations();
			recStatus = recResult.status;
			autoPlaylists = recResult.playlists;
			recommendedTracks = recResult.recommendedTracks;
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not refresh recommendations');
		} finally {
			refreshingRecs = false;
		}
	}

	async function playAutoPlaylist(pl: RecommendedPlaylistSummary) {
		try {
			const detail = await api.recommendationPlaylist(pl.id);
			if (detail.tracks.length) await player.playTracks(detail.tracks, 0);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not play this mix');
		}
	}

	async function scanLibrary() {
		if (scanning) return;
		scanning = true;
		try {
			await api.scanLibrary();
			toast.push('Library scan started');
			for (let i = 0; i < 80; i++) {
				await new Promise((resolve) => setTimeout(resolve, 1500));
				const result = await api.library();
				status = result;
				if (!result.scanning) break;
			}
			toast.success('Library scan finished');
			await loadAll();
			await libraryStore.refresh();
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not scan the library');
		} finally {
			scanning = false;
		}
	}

	async function playAlbum(album: Album) {
		try {
			const result = await api.tracks({
				album: album.album,
				albumArtist: album.albumArtist,
				limit: 500
			});
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not play this album');
		}
	}

	function openAlbum(album: Album) {
		void goto(
			`/library?tab=albums&album=${encodeURIComponent(album.album)}&albumArtist=${encodeURIComponent(album.albumArtist)}`
		);
	}
</script>

{#if loading}
	<div class="loadingline">Loading your library…</div>
{:else}
	<div
		class="hero"
		class:empty={isEmpty}
		role="group"
		aria-label="Suggested track"
		style:background-image={banner ? `url("${banner.replaceAll('"', '%22')}")` : 'none'}
		oncontextmenu={suggestedTrack ? (event) => ui.openTrackMenu(suggestedTrack, event) : undefined}
	>
		<div class="herocontent">
			{#if isEmpty}
				<span class="eyebrow">GET STARTED</span>
				<h2>Your library is waiting</h2>
				<p>
					Point Hitori at your music folder, then scan it once. Local playback works entirely offline.
				</p>
				<div class="actions">
					<button class="filled" type="button" onclick={scanLibrary} disabled={scanning}>
						<RefreshCw size={14} class={scanning ? 'spin' : ''} />
						{scanning ? 'Scanning…' : 'Scan library'}
					</button>
					<button class="outlined" type="button" onclick={() => goto('/settings?tab=general')}>
						Library settings
					</button>
				</div>
			{:else}
				{#key suggestedTrack?.id ?? heroAlbum?.album ?? 'fallback'}
					<div class="herosuggest">
						{#if suggestedTrack?.artworkUrl || heroAlbum?.artworkUrl}
							<div class="herocover">
								<Cover
									src={suggestedTrack?.artworkUrl ?? heroAlbum?.artworkUrl ?? null}
									alt=""
									loading="eager"
								/>
							</div>
						{/if}
						<div class="herotext">
							<span class="eyebrow">
								{recStatus?.reachable && recommendedTracks.length ? 'PICKED BY AUDIOMUSE-AI' : 'SUGGESTED FOR YOU'}
							</span>
							<h2>{suggestedTrack?.title ?? heroAlbum?.album ?? 'Hitori'}</h2>
							<p>
								{#if suggestedTrack}
									{suggestedTrack.artist} · {suggestedTrack.album}
								{:else if heroAlbum}
									{heroAlbum.albumArtist} · {heroAlbum.trackCount} tracks
									{#if heroAlbum.year}· {heroAlbum.year}{/if}
								{:else}
									Your quiet corner for focused listening.
								{/if}
							</p>
						</div>
					</div>
				{/key}
				<div class="actions">
					{#if suggestedTrack}
						<button
							class="filled"
							type="button"
							onclick={() => player.playSingleTrack(suggestedTrack)}
						>
							<Play size={14} /> Play now
						</button>
						<button
							class="tonal"
							type="button"
							onclick={() => player.addToQueue(suggestedTrack)}
						>
							<ListPlus size={14} /> Add to queue
						</button>
					{:else if heroAlbum}
						<button class="filled" type="button" onclick={() => playAlbum(heroAlbum)}>
							<Play size={14} /> Play album
						</button>
					{:else}
						<button class="filled" type="button" onclick={() => player.playRandom()}>
							<Play size={14} /> Start listening
						</button>
					{/if}
					<button class="outlined" type="button" onclick={nextSuggestion}>
						<Shuffle size={14} /> Next pick
					</button>
					<button class="outlined" type="button" onclick={() => goto('/library')}>
						Browse library
					</button>
					<button class="textbtn" type="button" onclick={() => player.playRandom()}>
						<Shuffle size={13} /> Shuffle all
					</button>
				</div>
			{/if}
		</div>
	</div>

	<div class="statgrid">
		<div class="statcard">
			<span class="statlabel"><LibraryIcon size={12} /> Tracks</span>
			<strong>{formatCount(status?.tracks ?? 0)}</strong>
		</div>
		<div class="statcard">
			<span class="statlabel"><Disc3 size={12} /> Albums</span>
			<strong>{formatCount(status?.albums ?? 0)}</strong>
		</div>
		<div class="statcard">
			<span class="statlabel"><Users size={12} /> Artists</span>
			<strong>{formatCount(status?.artists ?? 0)}</strong>
		</div>
		<div class="statcard">
			<span class="statlabel"><Clock size={12} /> Listening time</span>
			<strong>{formatDurationLong(stats?.totals.listenedSecs ?? 0)}</strong>
			<small>{formatCount(stats?.totals.plays ?? 0)} {(stats?.totals.plays ?? 0) === 1 ? 'play' : 'plays'}</small>
		</div>
	</div>

	{#if !isEmpty && autoPlaylists.length}
		<div class="sectionline">
			<div class="shelf-heading">
				<h2><Sparkles size={15} class="shelf-sparkle" /> Made for you</h2>
				{#if recStatus?.analyzing}
					<span class="pill shelf-pill accent">AudioMuse analyzing…</span>
				{:else if recStatus?.reachable}
					<span class="pill shelf-pill ok">AudioMuse-AI</span>
				{/if}
			</div>
			<div class="shelf-actions">
				<button
					class="textbtn"
					type="button"
					onclick={refreshRecommendations}
					disabled={refreshingRecs}
					title="Refresh automatic playlists"
				>
					<RefreshCw size={12} class={refreshingRecs ? 'spin' : ''} /> Refresh
				</button>
				<a class="textbtn" href="/playlists">All playlists</a>
			</div>
		</div>
		<div class="netflix-row" role="region" aria-label="Made for you automatic playlists">
			{#each autoPlaylists as pl (pl.id)}
				<article class="librarycard playlistcard netflix-card">
					<div class="coverwrap">
						<PlaylistCover previews={pl.previewArtworks} alt={`${pl.title} cover`} />
						<button
							class="coveropen"
							type="button"
							aria-label={`Open ${pl.title}`}
							onclick={() => (selectedPlaylist = pl)}
						></button>
						{#if pl.reason}
							<span class="reason-badge">{pl.reason}</span>
						{/if}
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${pl.title}`}
							onclick={() => playAutoPlaylist(pl)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{pl.title}</strong>
					<small title={pl.subtitle}>
						{pl.trackCount} tracks · {formatTime(pl.durationSecs)}
					</small>
				</article>
			{/each}
		</div>
	{/if}

	{#if !isEmpty && recommendedTracks.length}
		<div class="sectionline">
			<h2>Recommended for you</h2>
			<button
				class="textbtn"
				type="button"
				onclick={() => player.playTracks(recommendedTracks, 0)}
			>
				<Play size={12} /> Play all
			</button>
		</div>
		<div class="netflix-row tracks-row" role="region" aria-label="Recommended tracks">
			{#each recommendedTracks as track (track.id)}
				<article
					class="librarycard netflix-track-card"
					oncontextmenu={(event) => ui.openTrackMenu(track, event)}
				>
					<div class="coverwrap">
						<Cover src={track.artworkUrl} alt={`${track.album} cover`} />
						<button
							class="coveropen"
							type="button"
							aria-label={`Play ${track.title}`}
							onclick={() => player.playSingleTrack(track)}
						></button>
						<button
							class="iconbtn cardmenu"
							type="button"
							aria-label={`More actions for ${track.title}`}
							title="Track actions"
							onclick={(event) => ui.openTrackMenu(track, event)}
						>
							<MoreVertical size={15} />
						</button>
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${track.title}`}
							onclick={() => player.playSingleTrack(track)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{track.title}</strong>
					<small>{track.artist} · {formatTime(track.durationSecs)}</small>
				</article>
			{/each}
		</div>
	{/if}

	<div class="sectionline">
		<h2>Recently played</h2>
		<a class="textbtn" href="/stats">View Wrapped & stats</a>
	</div>
	{#if recentlyPlayed.length}
		<div class="cardgrid" style="--library-card-width:150px">
			{#each recentlyPlayed as track (track.id)}
				<article class="librarycard" oncontextmenu={(event) => ui.openTrackMenu(track, event)}>
					<div class="coverwrap">
						<Cover src={track.artworkUrl} alt={`${track.album} cover`} />
						<button
							class="coveropen"
							type="button"
							aria-label={`Play ${track.title}`}
							onclick={() => player.playSingleTrack(track)}
						></button>
						<button
							class="iconbtn cardmenu"
							type="button"
							aria-label={`More actions for ${track.title}`}
							title="Track actions"
							onclick={(event) => ui.openTrackMenu(track, event)}
						>
							<MoreVertical size={15} />
						</button>
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${track.title}`}
							onclick={() => player.playSingleTrack(track)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{track.title}</strong>
					<small>{track.artist} · {formatTime(track.durationSecs)}</small>
				</article>
			{/each}
		</div>
	{:else}
		<div class="emptystate">
			<Clock size={22} />
			<strong>Nothing played yet</strong>
			<span>Your recent tracks will appear here once you start listening.</span>
		</div>
	{/if}

	<div class="sectionline">
		<h2>Recently added albums</h2>
		<a class="textbtn" href="/library?tab=albums">Open library</a>
	</div>
	{#if albums.length}
		<div class="cardgrid" style="--library-card-width:160px">
			{#each albums.slice(0, 12) as album (album.album + '-' + album.albumArtist)}
				<article class="librarycard" oncontextmenu={(event) => ui.openAlbumMenu(album, event)}>
					<div class="coverwrap">
						<Cover src={album.artworkUrl} alt={`${album.album} cover`} />
						<button
							class="coveropen"
							type="button"
							aria-label={`Open ${album.album}`}
							onclick={() => openAlbum(album)}
						></button>
						<button
							class="iconbtn cardmenu"
							type="button"
							aria-label={`Actions for ${album.album}`}
							title="Album actions"
							onclick={(event) => ui.openAlbumMenu(album, event)}
						>
							<MoreVertical size={15} />
						</button>
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${album.album}`}
							onclick={() => playAlbum(album)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{album.album}</strong>
					<small>
						{album.albumArtist}{#if album.year} · {album.year}{/if}
					</small>
				</article>
			{/each}
		</div>
	{:else}
		<div class="emptystate">
			<Disc3 size={22} />
			<strong>No albums yet</strong>
			<span>{isEmpty ? 'Scan your library to get started.' : 'Albums will appear once tracks are scanned.'}</span>
		</div>
	{/if}
{/if}

<AutomaticPlaylistModal
	playlist={selectedPlaylist}
	onclose={() => (selectedPlaylist = null)}
	onsaved={() => void libraryStore.refreshPlaylists()}
/>

<style>
	.shelf-heading {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.shelf-heading h2 {
		display: inline-flex;
		align-items: center;
		gap: 6px;
	}
	.shelf-heading :global(.shelf-sparkle) {
		color: var(--accent);
	}
	.shelf-actions {
		display: flex;
		align-items: center;
		gap: 10px;
	}
	.shelf-pill.accent {
		background: color-mix(in srgb, var(--accent) 18%, transparent);
		color: var(--accent);
	}
	.shelf-pill.ok {
		background: color-mix(in srgb, var(--ok) 18%, transparent);
		color: var(--ok);
	}
	.netflix-row {
		display: flex;
		gap: 14px;
		overflow-x: auto;
		padding: 4px 2px 12px;
		scroll-snap-type: x proximity;
		scrollbar-width: thin;
	}
	.netflix-card {
		flex: 0 0 184px;
		scroll-snap-align: start;
	}
	.netflix-track-card {
		flex: 0 0 156px;
		scroll-snap-align: start;
	}
	.reason-badge {
		position: absolute;
		top: 8px;
		left: 8px;
		z-index: 2;
		padding: 2px 7px;
		border-radius: 999px;
		font-size: 9px;
		font-weight: 700;
		letter-spacing: 0.05em;
		background: rgb(15 12 22 / 0.78);
		color: var(--accent);
		backdrop-filter: blur(8px);
		pointer-events: none;
	}
</style>
