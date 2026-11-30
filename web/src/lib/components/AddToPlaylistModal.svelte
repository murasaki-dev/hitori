<script lang="ts">
	import { api, type PlaylistSummary } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatTime } from '$lib/format';
	import Modal from './Modal.svelte';

	let {
		open = false,
		trackIds = [],
		onclose,
		ondone
	}: {
		open?: boolean;
		trackIds?: number[];
		onclose: () => void;
		ondone?: () => void;
	} = $props();

	let playlists = $state<PlaylistSummary[]>([]);
	let loading = $state(false);
	let selected = $state<number | null>(null);
	let newName = $state('');
	let busy = $state(false);
	let error = $state('');

	$effect(() => {
		if (open) void load();
	});

	async function load() {
		loading = true;
		error = '';
		newName = '';
		selected = null;
		try {
			playlists = (await api.playlists()).playlists;
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load playlists';
		} finally {
			loading = false;
		}
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (!trackIds.length) return;
		error = '';
		busy = true;
		try {
			if (newName.trim()) {
				const created = await api.createPlaylist({ name: newName.trim(), trackIds });
				toast.success(`Created “${created.name}” with ${trackIds.length} track${trackIds.length === 1 ? '' : 's'}`);
			} else if (selected !== null) {
				await api.addPlaylistTracks(selected, trackIds);
				const playlist = playlists.find((p) => p.id === selected);
				toast.success(`Added to “${playlist?.name ?? 'playlist'}”`);
			} else {
				error = 'Choose a playlist or enter a new name';
				return;
			}
			await libraryStore.refreshPlaylists();
			ondone?.();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not add tracks';
		} finally {
			busy = false;
		}
	}
</script>

<Modal open={open} title="Add to playlist" onclose={onclose}>
	<form class="modalbody" onsubmit={submit}>
		<p class="muted" style="font-size:11px;margin:0 0 8px">
			{trackIds.length} track{trackIds.length === 1 ? '' : 's'} selected
		</p>

		{#if loading}
			<p class="muted" style="font-size:11px">Loading playlists…</p>
		{:else if playlists.length}
			<div class="modallist">
				{#each playlists as playlist (playlist.id)}
					<button
						type="button"
						class="modallistrow"
						class:chosen={selected === playlist.id}
						onclick={() => {
							selected = playlist.id;
							newName = '';
						}}
					>
						<img
							src={playlist.coverUrl || playlist.previewArtworks[0] || '/default-cover.svg'}
							alt=""
						/>
						<span class="listtext">
							<strong>{playlist.name}</strong>
							<small>{playlist.trackCount} tracks · {formatTime(playlist.durationSecs)}</small>
						</span>
						{#if selected === playlist.id}
							<span class="badge ok">Selected</span>
						{/if}
					</button>
				{/each}
			</div>
		{:else}
			<p class="muted" style="font-size:11px">No playlists yet — create one below.</p>
		{/if}

		<label style="margin-top:12px">
			New playlist name
			<input
				bind:value={newName}
				placeholder="e.g. Late night synths"
				maxlength="200"
				oninput={() => (selected = null)}
			/>
		</label>

		{#if error}<p class="formerror" role="alert">{error}</p>{/if}

		<div class="modalfoot">
			<button class="outlined" type="button" onclick={onclose}>Cancel</button>
			<button class="filled" disabled={busy || !trackIds.length}>
				{busy ? 'Adding…' : newName.trim() ? 'Create & add' : 'Add to playlist'}
			</button>
		</div>
	</form>
</Modal>
