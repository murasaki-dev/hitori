<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { ListMusic, Play, Plus } from 'lucide-svelte';
	import { api, type PlaylistSummary } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatTime } from '$lib/format';
	import AutomaticPlaylists from '$lib/components/AutomaticPlaylists.svelte';
	import PlaylistCover from '$lib/components/PlaylistCover.svelte';
	import PlaylistContextMenu from '$lib/components/PlaylistContextMenu.svelte';
	import Modal from '$lib/components/Modal.svelte';

	let playlists = $state<PlaylistSummary[]>([]);
	let loading = $state(true);
	let error = $state('');
	let createOpen = $state(false);
	let newName = $state('');
	let newDescription = $state('');
	let creating = $state(false);
	let createError = $state('');
	let contextMenu = $state<{ x: number; y: number; playlist: PlaylistSummary } | null>(null);

	onMount(() => {
		void load();
	});

	async function load() {
		loading = true;
		try {
			playlists = (await api.playlists()).playlists;
			libraryStore.playlists = playlists;
			error = '';
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load playlists';
		} finally {
			loading = false;
		}
	}

	async function playPlaylist(playlist: PlaylistSummary) {
		try {
			const detail = await api.playlist(playlist.id);
			if (detail.tracks.length) await player.playTracks(detail.tracks.map((entry) => entry.track), 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this playlist');
		}
	}

	function openMenu(event: MouseEvent, playlist: PlaylistSummary) {
		event.preventDefault();
		contextMenu = { x: event.clientX, y: event.clientY, playlist };
	}

	async function createPlaylist(event: SubmitEvent) {
		event.preventDefault();
		createError = '';
		creating = true;
		try {
			const created = await api.createPlaylist({
				name: newName,
				description: newDescription
			});
			toast.success(`Created “${created.name}”`);
			await libraryStore.refreshPlaylists();
			createOpen = false;
			newName = '';
			newDescription = '';
			await goto(`/playlists/${created.id}`);
		} catch (caught) {
			createError = caught instanceof Error ? caught.message : 'Could not create the playlist';
		} finally {
			creating = false;
		}
	}
</script>

<div class="pagetitle">
	<h1>Playlists</h1>
	<p>Explore mixes made for you in the background and your saved playlists.</p>
</div>

<AutomaticPlaylists onSaved={() => void load()} />

<section aria-labelledby="saved-playlists-heading">
	<h2 id="saved-playlists-heading">Saved playlists</h2>
	<div class="pageactions">
		<button class="filled" type="button" onclick={() => (createOpen = true)}>
			<Plus size={15} /> New playlist
		</button>
	</div>

	{#if loading}
		<div class="loadingline">Loading playlists…</div>
	{:else if error}
		<div class="notice" role="alert">{error}</div>
	{:else if !playlists.length}
		<div class="emptystate">
			<ListMusic size={24} />
			<strong>No saved playlists yet</strong>
			<span>Create your first playlist, then add tracks from anywhere in the library.</span>
			<button class="filled" type="button" onclick={() => (createOpen = true)}>
				<Plus size={14} /> New playlist
			</button>
		</div>
	{:else}
		<div class="cardgrid" style="--library-card-width:180px">
			{#each playlists as playlist (playlist.id)}
				<article class="librarycard playlistcard" oncontextmenu={(event) => openMenu(event, playlist)}>
					<div class="coverwrap">
						<PlaylistCover
							coverUrl={playlist.coverUrl}
							previews={playlist.previewArtworks}
							alt={`${playlist.name} cover`}
						/>
						<button
							class="coveropen"
							type="button"
							aria-label={`Open ${playlist.name}`}
							onclick={() => goto(`/playlists/${playlist.id}`)}
						></button>
						<button
							class="quickplay"
							type="button"
							aria-label={`Play ${playlist.name}`}
							onclick={() => playPlaylist(playlist)}
						>
							<Play size={14} />
						</button>
					</div>
					<strong>{playlist.name}</strong>
					<div class="cardmeta">
						<span>{playlist.trackCount} tracks</span>
						<span class="dot">·</span>
						<span class="tabular">{formatTime(playlist.durationSecs)}</span>
					</div>
				</article>
			{/each}
		</div>
	{/if}
</section>

{#if contextMenu}
	<PlaylistContextMenu
		x={contextMenu.x}
		y={contextMenu.y}
		playlist={contextMenu.playlist}
		onclose={() => (contextMenu = null)}
		onchanged={() => void load()}
	/>
{/if}

<Modal open={createOpen} title="New playlist" onclose={() => (createOpen = false)} narrow>
	<form class="modalbody" onsubmit={createPlaylist}>
		<div class="modalfields">
			<label>
				Playlist name
				<input bind:value={newName} required maxlength="200" placeholder="Late night synths" />
			</label>
			<label>
				Description <small>(optional)</small>
				<textarea bind:value={newDescription} rows="3" maxlength="2000" placeholder="A slow descent into warm analog haze."></textarea>
			</label>
		</div>
		{#if createError}<p class="formerror" role="alert">{createError}</p>{/if}
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (createOpen = false)}>Cancel</button>
			<button class="filled" disabled={creating}>
				{creating ? 'Creating…' : 'Create playlist'}
			</button>
		</div>
	</form>
</Modal>
