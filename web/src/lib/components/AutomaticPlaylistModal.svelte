<script lang="ts">
	import { BookmarkPlus, Check, Play, Shuffle, Sparkles } from 'lucide-svelte';
	import { goto } from '$app/navigation';
	import {
		api,
		type PlaylistDetail,
		type RecommendedPlaylistDetail,
		type RecommendedPlaylistSummary
	} from '$lib/stores/api';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatDurationLong, formatTime } from '$lib/format';
	import Modal from '$lib/components/Modal.svelte';
	import PlaylistCover from '$lib/components/PlaylistCover.svelte';
	import Cover from '$lib/components/Cover.svelte';

	let {
		playlist = null,
		onclose,
		onsaved
	}: {
		playlist: RecommendedPlaylistSummary | null;
		onclose: () => void;
		onsaved?: (saved: PlaylistDetail) => void;
	} = $props();

	let detail = $state<RecommendedPlaylistDetail | null>(null);
	let loading = $state(false);
	let saving = $state(false);
	let saved = $state<PlaylistDetail | null>(null);
	let error = $state('');

	$effect(() => {
		const current = playlist;
		detail = null;
		saved = null;
		error = '';
		if (!current) return;
		loading = true;
		void api
			.recommendationPlaylist(current.id)
			.then((res) => {
				if (playlist?.id === current.id) detail = res;
			})
			.catch((err) => {
				if (playlist?.id === current.id) {
					error = err instanceof Error ? err.message : 'Could not load playlist tracks';
				}
			})
			.finally(() => {
				if (playlist?.id === current.id) loading = false;
			});
	});

	async function playAll(startIndex = 0) {
		if (!detail?.tracks.length) return;
		await player.playTracks(detail.tracks, startIndex);
	}

	async function playShuffled() {
		if (!detail?.tracks.length) return;
		const copy = [...detail.tracks];
		for (let i = copy.length - 1; i > 0; i--) {
			const j = Math.floor(Math.random() * (i + 1));
			[copy[i], copy[j]] = [copy[j], copy[i]];
		}
		await player.playTracks(copy, 0);
	}

	async function saveToPlaylists() {
		if (!playlist || saving || saved) return;
		saving = true;
		try {
			saved = await api.saveRecommendationPlaylist(playlist.id);
			toast.success(`Saved “${saved.name}” to your playlists`);
			onsaved?.(saved);
		} catch (err) {
			toast.error(err instanceof Error ? err.message : 'Could not save playlist');
		} finally {
			saving = false;
		}
	}
</script>

<Modal open={!!playlist} title={playlist?.title ?? 'Automatic playlist'} {onclose}>
	{#if playlist}
		<div class="automodal">
			<div class="automodal-head">
				<div class="automodal-cover">
					<PlaylistCover previews={playlist.previewArtworks} alt={playlist.title} />
				</div>
				<div class="automodal-meta">
					<div class="automodal-badges">
						{#if playlist.reason}
							<span class="pill accent"><Sparkles size={11} /> {playlist.reason}</span>
						{/if}
						{#if playlist.source === 'audiomuse'}
							<span class="pill">AudioMuse-AI</span>
						{/if}
					</div>
					<h3>{playlist.title}</h3>
					{#if playlist.subtitle}
						<p class="muted">{playlist.subtitle}</p>
					{/if}
					<div class="automodal-stats muted">
						<span>{playlist.trackCount} {playlist.trackCount === 1 ? 'track' : 'tracks'}</span>
						{#if playlist.durationSecs > 0}
							<span>·</span>
							<span>{formatDurationLong(playlist.durationSecs)}</span>
						{/if}
					</div>
					<div class="automodal-actions">
						<button
							class="filled"
							type="button"
							onclick={() => playAll(0)}
							disabled={loading || !detail?.tracks.length}
						>
							<Play size={14} /> Play mix
						</button>
						<button
							class="tonal"
							type="button"
							onclick={playShuffled}
							disabled={loading || !detail?.tracks.length}
						>
							<Shuffle size={14} /> Shuffle
						</button>
						{#if saved}
							<button class="outlined" type="button" onclick={() => { onclose(); void goto(`/playlists/${saved!.id}`); }}>
								<Check size={14} /> Open saved
							</button>
						{:else}
							<button
								class="outlined"
								type="button"
								onclick={saveToPlaylists}
								disabled={saving || loading || !detail?.tracks.length}
							>
								<BookmarkPlus size={14} /> {saving ? 'Saving…' : 'Save to playlists'}
							</button>
						{/if}
					</div>
				</div>
			</div>

			{#if loading}
				<div class="loadingline">Loading tracks…</div>
			{:else if error}
				<div class="notice" role="alert">{error}</div>
			{:else if detail?.tracks.length}
				<div class="automodal-list">
					{#each detail.tracks as track, idx (track.id)}
						<button
							class="automodal-row"
							type="button"
							onclick={() => playAll(idx)}
							oncontextmenu={(event) => ui.openTrackMenu(track, event)}
						>
							<span class="automodal-num muted tabular">{idx + 1}</span>
							<div class="automodal-thumb">
								<Cover src={track.artworkUrl} alt="" />
							</div>
							<span class="automodal-track">
								<strong>{track.title}</strong>
								<small class="muted">{track.artist} · {track.album}</small>
							</span>
							<span class="muted tabular automodal-dur">{formatTime(track.durationSecs)}</span>
						</button>
					{/each}
				</div>
			{:else}
				<p class="muted">No tracks available in this mix yet.</p>
			{/if}
		</div>
	{/if}
</Modal>

<style>
	.automodal {
		display: flex;
		flex-direction: column;
		gap: 14px;
	}
	.automodal-head {
		display: flex;
		gap: 16px;
		align-items: center;
		flex-wrap: wrap;
	}
	.automodal-cover {
		width: 112px;
		height: 112px;
		border-radius: 12px;
		overflow: hidden;
		flex-shrink: 0;
		border: 1px solid var(--line);
	}
	.automodal-meta {
		flex: 1;
		min-width: 200px;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
	.automodal-meta h3 {
		margin: 0;
		font-size: 1.2rem;
	}
	.automodal-meta p {
		margin: 0;
		font-size: 12px;
	}
	.automodal-badges {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.automodal-badges .pill.accent {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		background: color-mix(in srgb, var(--accent) 20%, transparent);
		color: var(--accent);
		border-color: color-mix(in srgb, var(--accent) 40%, transparent);
	}
	.automodal-stats {
		display: flex;
		gap: 6px;
		font-size: 11.5px;
	}
	.automodal-actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin-top: 4px;
	}
	.automodal-list {
		max-height: 360px;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		border-top: 1px solid var(--line);
		padding-top: 6px;
	}
	.automodal-row {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 7px 8px;
		border-radius: 8px;
		text-align: left;
		width: 100%;
	}
	.automodal-row:hover {
		background: var(--surface-high);
	}
	.automodal-num {
		width: 22px;
		text-align: right;
		font-size: 11px;
		flex-shrink: 0;
	}
	.automodal-thumb {
		width: 34px;
		height: 34px;
		border-radius: 6px;
		overflow: hidden;
		flex-shrink: 0;
	}
	.automodal-track {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
	}
	.automodal-track strong,
	.automodal-track small {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.automodal-track small {
		font-size: 11px;
	}
	.automodal-dur {
		font-size: 11px;
		flex-shrink: 0;
	}
</style>
