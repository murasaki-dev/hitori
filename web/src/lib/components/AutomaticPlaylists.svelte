<script lang="ts">
	import { onMount } from 'svelte';
	import { Play, RefreshCw, Sparkles } from 'lucide-svelte';
	import { formatTime } from '$lib/format';
	import {
		api,
		type RecommendationStatus,
		type RecommendedPlaylistSummary
	} from '$lib/stores/api';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import PlaylistCover from '$lib/components/PlaylistCover.svelte';
	import AutomaticPlaylistModal from '$lib/components/AutomaticPlaylistModal.svelte';

	let { onSaved }: { onSaved: () => void } = $props();

	let status = $state<RecommendationStatus | null>(null);
	let playlists = $state<RecommendedPlaylistSummary[]>([]);
	let loading = $state(true);
	let refreshing = $state(false);
	let selected = $state<RecommendedPlaylistSummary | null>(null);

	onMount(() => {
		void load();
	});

	async function load() {
		loading = true;
		try {
			const res = await api.recommendations();
			status = res.status;
			playlists = res.playlists;
		} catch (err) {
			toast.error(err instanceof Error ? err.message : 'Could not load automatic playlists');
		} finally {
			loading = false;
		}
	}

	async function refreshNow() {
		if (refreshing) return;
		refreshing = true;
		try {
			await api.refreshRecommendations();
			toast.push('Refreshing mixes in the background…');
			await new Promise((r) => setTimeout(r, 1800));
			await load();
		} catch (err) {
			toast.error(err instanceof Error ? err.message : 'Could not refresh mixes');
		} finally {
			refreshing = false;
		}
	}

	async function playMix(pl: RecommendedPlaylistSummary) {
		try {
			const detail = await api.recommendationPlaylist(pl.id);
			if (detail.tracks.length) await player.playTracks(detail.tracks, 0);
		} catch (err) {
			toast.error(err instanceof Error ? err.message : 'Could not play this mix');
		}
	}
</script>

<section class="auto-section" aria-labelledby="automatic-heading">
	<div class="auto-header">
		<div class="auto-title">
			<Sparkles size={18} class="auto-icon" aria-hidden="true" />
			<div>
				<h2 id="automatic-heading">Made for you</h2>
				<p class="muted">
					Updated automatically in the background from your library and listening history.
				</p>
			</div>
		</div>
		<div class="auto-meta">
			{#if status?.analyzing}
				<span class="pill accent">AudioMuse analyzing…</span>
			{:else if status?.reachable}
				<span class="pill ok">AudioMuse active</span>
			{/if}
			<button
				class="outlined"
				type="button"
				onclick={refreshNow}
				disabled={refreshing || loading}
				title="Refresh automatic playlists"
			>
				<RefreshCw size={13} class={refreshing ? 'spin' : ''} />
				{refreshing ? 'Refreshing…' : 'Refresh'}
			</button>
		</div>
	</div>

	{#if loading}
		<div class="loadingline">Loading mixes…</div>
	{:else if playlists.length}
		<div class="cardgrid" style="--library-card-width:180px">
			{#each playlists as pl (pl.id)}
				<article class="librarycard playlistcard">
					<div class="coverwrap">
						<PlaylistCover previews={pl.previewArtworks} alt={`${pl.title} cover`} />
						<button
							class="coveropen"
							type="button"
							aria-label={`Open ${pl.title}`}
							onclick={() => (selected = pl)}
						></button>
						{#if pl.reason}
							<span class="reason-badge">{pl.reason}</span>
						{/if}
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${pl.title}`}
							onclick={() => playMix(pl)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{pl.title}</strong>
					<div class="cardmeta">
						<span>{pl.trackCount} tracks</span>
						<span class="dot">·</span>
						<span class="tabular">{formatTime(pl.durationSecs)}</span>
					</div>
				</article>
			{/each}
		</div>
	{:else}
		<div class="emptystate">
			<Sparkles size={20} />
			<strong>Mixes are preparing</strong>
			<span>Scan your library and play a few tracks — Hitori builds automatic mixes in the background.</span>
		</div>
	{/if}
</section>

<AutomaticPlaylistModal
	playlist={selected}
	onclose={() => (selected = null)}
	onsaved={() => onSaved()}
/>

<style>
	.auto-section {
		margin-bottom: 24px;
	}
	.auto-header {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: 12px;
		flex-wrap: wrap;
		margin-bottom: 14px;
	}
	.auto-title {
		display: flex;
		align-items: flex-start;
		gap: 10px;
	}
	.auto-title :global(.auto-icon) {
		color: var(--accent);
		margin-top: 3px;
		flex-shrink: 0;
	}
	.auto-title h2 {
		margin: 0;
		font-size: 1.1rem;
	}
	.auto-title p {
		margin: 2px 0 0;
		font-size: 12px;
	}
	.auto-meta {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.pill.accent {
		background: color-mix(in srgb, var(--accent) 18%, transparent);
		color: var(--accent);
	}
	.pill.ok {
		background: color-mix(in srgb, var(--ok) 18%, transparent);
		color: var(--ok);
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
