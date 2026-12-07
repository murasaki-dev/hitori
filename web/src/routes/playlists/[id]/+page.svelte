<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/stores';
	import {
		Camera,
		ChevronDown,
		ChevronLeft,
		ChevronUp,
		Download,
		GripVertical,
		ListMusic,
		MoreHorizontal,
		Pencil,
		Play,
		Plus,
		Search,
		Shuffle,
		Trash2
	} from 'lucide-svelte';
	import {
		api,
		type PlaylistDetail,
		type Track
	} from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { downloadM3U, formatTime } from '$lib/format';
	import PlaylistCover from '$lib/components/PlaylistCover.svelte';
	import Modal from '$lib/components/Modal.svelte';
	import Cover from '$lib/components/Cover.svelte';
	import { ui } from '$lib/stores/ui.svelte';

	const playlistId = $derived(Number($page.params.id));

	let playlist = $state<PlaylistDetail | null>(null);
	let loading = $state(true);
	let error = $state('');
	let title = $state('');
	let description = $state('');
	let savingMeta = $state(false);

	let coverInput = $state<HTMLInputElement | null>(null);
	let uploadingCover = $state(false);

	let addOpen = $state(false);
	let addQuery = $state('');
	let addResults = $state<Track[]>([]);
	let addLoading = $state(false);
	let selectedIds = $state<number[]>([]);
	let adding = $state(false);
	let addError = $state('');
	let addTimer: ReturnType<typeof setTimeout> | null = null;

	let deleteOpen = $state(false);
	let deleting = $state(false);

	let dragIndex = $state<number | null>(null);
	let dropIndex = $state<number | null>(null);
	let reordering = $state(false);

	let lastLoaded = 0;
	let lastDataVersion = ui.dataVersion;

	$effect(() => {
		const id = playlistId;
		if (!Number.isFinite(id) || id <= 0 || id === lastLoaded) return;
		lastLoaded = id;
		void load(id);
	});

	$effect(() => {
		const version = ui.dataVersion;
		if (version === lastDataVersion) return;
		lastDataVersion = version;
		if (playlist && !loading) void load(playlist.id);
	});

	async function load(id: number) {
		loading = true;
		error = '';
		try {
			const result = await api.playlist(id);
			applyPlaylist(result);
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load this playlist';
			playlist = null;
		} finally {
			loading = false;
		}
	}

	function applyPlaylist(next: PlaylistDetail) {
		playlist = next;
		title = next.name;
		description = next.description;
	}

	async function saveTitle() {
		if (!playlist || savingMeta) return;
		const nextTitle = title.trim();
		if (!nextTitle) {
			title = playlist.name;
			return;
		}
		if (nextTitle === playlist.name) return;
		savingMeta = true;
		try {
			const updated = await api.updatePlaylist(playlist.id, { name: nextTitle });
			applyPlaylist(updated);
			await libraryStore.refreshPlaylists();
			toast.success('Playlist renamed');
		} catch (caught) {
			title = playlist.name;
			toast.error(caught instanceof Error ? caught.message : 'Could not rename playlist');
		} finally {
			savingMeta = false;
		}
	}

	async function saveDescription() {
		if (!playlist || savingMeta) return;
		if (description === playlist.description) return;
		savingMeta = true;
		try {
			await api.updatePlaylist(playlist.id, { description });
			playlist = { ...playlist, description };
		} catch (caught) {
			description = playlist.description;
			toast.error(caught instanceof Error ? caught.message : 'Could not save description');
		} finally {
			savingMeta = false;
		}
	}

	async function uploadCover(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file || !playlist) return;
		uploadingCover = true;
		try {
			const upload = await api.upload('playlist', file);
			applyPlaylist(await api.updatePlaylist(playlist.id, { coverUrl: upload.url }));
			await libraryStore.refreshPlaylists();
			toast.success('Playlist cover updated');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not upload the cover');
		} finally {
			uploadingCover = false;
		}
	}

	async function removeCover() {
		if (!playlist) return;
		try {
			applyPlaylist(await api.updatePlaylist(playlist.id, { coverUrl: null }));
			await libraryStore.refreshPlaylists();
			toast.push('Playlist cover removed');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not remove the cover');
		}
	}

	function playAll() {
		if (!playlist?.tracks.length) return;
		void player.playTracks(playlist.tracks.map((entry) => entry.track), 0);
	}

	function shuffleAll() {
		if (!playlist?.tracks.length) return;
		void player.playShuffled(playlist.tracks.map((entry) => entry.track));
	}

	async function openAdd() {
		addOpen = true;
		addQuery = '';
		selectedIds = [];
		addError = '';
		await searchAddTracks();
	}

	async function searchAddTracks() {
		addLoading = true;
		try {
			addResults = (
				await api.tracks({ q: addQuery.trim() || undefined, sort: 'default', limit: 100 })
			).tracks;
		} catch (caught) {
			addError = caught instanceof Error ? caught.message : 'Could not search the library';
		} finally {
			addLoading = false;
		}
	}

	function debounceAddSearch() {
		if (addTimer) clearTimeout(addTimer);
		addTimer = setTimeout(() => void searchAddTracks(), 260);
	}

	function toggleSelected(id: number) {
		selectedIds = selectedIds.includes(id)
			? selectedIds.filter((item) => item !== id)
			: [...selectedIds, id];
	}

	async function addSelectedTracks() {
		if (!playlist || !selectedIds.length) return;
		adding = true;
		addError = '';
		try {
			applyPlaylist(await api.addPlaylistTracks(playlist.id, selectedIds));
			await libraryStore.refreshPlaylists();
			toast.success(`Added ${selectedIds.length} track${selectedIds.length === 1 ? '' : 's'}`);
			addOpen = false;
		} catch (caught) {
			addError = caught instanceof Error ? caught.message : 'Could not add tracks';
		} finally {
			adding = false;
		}
	}

	async function removeEntry(entryId: number) {
		if (!playlist) return;
		try {
			applyPlaylist(await api.removePlaylistEntry(playlist.id, entryId));
			await libraryStore.refreshPlaylists();
			toast.push('Track removed');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not remove the track');
		}
	}

	async function saveOrder(entryIds: number[]) {
		if (!playlist) return;
		reordering = true;
		try {
			applyPlaylist(await api.reorderPlaylist(playlist.id, entryIds));
			await libraryStore.refreshPlaylists();
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not reorder the playlist');
			await load(playlist.id);
		} finally {
			reordering = false;
		}
	}

	function moveEntry(from: number, to: number) {
		if (!playlist) return;
		if (to < 0 || to >= playlist.tracks.length || from === to) return;
		const next = [...playlist.tracks];
		const [moved] = next.splice(from, 1);
		next.splice(to, 0, moved);
		playlist = { ...playlist, tracks: next };
		void saveOrder(next.map((entry) => entry.entryId));
	}

	function dropOn(index: number) {
		if (!playlist || dragIndex === null) {
			dragIndex = null;
			dropIndex = null;
			return;
		}
		moveEntry(dragIndex, index);
		dragIndex = null;
		dropIndex = null;
	}

	async function deletePlaylist() {
		if (!playlist) return;
		deleting = true;
		try {
			await api.deletePlaylist(playlist.id);
			await libraryStore.refreshPlaylists();
			toast.success('Playlist deleted');
			await goto('/playlists');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not delete the playlist');
		} finally {
			deleting = false;
			deleteOpen = false;
		}
	}

	function exportM3U() {
		if (playlist) downloadM3U(playlist);
	}

	function openMenu(event: MouseEvent, track: Track) {
		ui.openTrackMenu(track, event, { onchanged: () => playlist && load(playlist.id) });
	}

	function playFrom(track: Track, index: number) {
		if (!playlist) return;
		void player.playTracks(playlist.tracks.map((entry) => entry.track), index);
	}
</script>

{#if loading}
	<div class="loadingline">Loading playlist…</div>
{:else if error || !playlist}
	<div class="notice" role="alert">{error || 'Playlist not found'}</div>
	<button class="outlined" type="button" onclick={() => goto('/playlists')} style="margin-top:12px">
		<ChevronLeft size={14} /> Back to playlists
	</button>
{:else}
	<button class="textbtn backbtn" type="button" onclick={() => goto('/playlists')}>
		<ChevronLeft size={14} /> All playlists
	</button>

	<div class="detailhero playlisthero">
		<div class="detailart">
			<PlaylistCover coverUrl={playlist.coverUrl} previews={playlist.previewArtworks} alt={`${playlist.name} cover`} />
			<button
				class="artedit"
				type="button"
				onclick={() => coverInput?.click()}
				disabled={uploadingCover}
				aria-label="Upload playlist cover"
			>
				<Camera size={16} /> {uploadingCover ? 'Uploading…' : 'Change cover'}
			</button>
			<input
				bind:this={coverInput}
				type="file"
				accept="image/png,image/jpeg,image/webp,image/gif"
				hidden
				onchange={uploadCover}
			/>
		</div>
		<div class="detailinfo">
			<span class="eyebrow">PLAYLIST</span>
			<input
				class="editabletitle"
				bind:value={title}
				onblur={saveTitle}
				onkeydown={(event) => {
					if (event.key === 'Enter') event.currentTarget.blur();
				}}
				aria-label="Playlist name"
				maxlength="200"
			/>
			<textarea
				class="editdesc"
				bind:value={description}
				onblur={saveDescription}
				placeholder="Add a description…"
				aria-label="Playlist description"
				rows="2"
				maxlength="2000"
			></textarea>
			<div class="detailmeta">
				<span>{playlist.trackCount} tracks</span>
				<span>· {formatTime(playlist.durationSecs)}</span>
				{#if savingMeta}<span>· Saving…</span>{/if}
			</div>
			<div class="actions">
				<button class="filled" type="button" onclick={playAll} disabled={!playlist.tracks.length}>
					<Play size={14} /> Play
				</button>
				<button class="tonal" type="button" onclick={shuffleAll} disabled={!playlist.tracks.length}>
					<Shuffle size={14} /> Shuffle
				</button>
				<button class="outlined" type="button" onclick={openAdd}>
					<Plus size={14} /> Add tracks
				</button>
				<button class="outlined" type="button" onclick={exportM3U} disabled={!playlist.tracks.length}>
					<Download size={14} /> Export M3U
				</button>
				{#if playlist.coverUrl}
					<button class="textbtn" type="button" onclick={removeCover}>Remove cover</button>
				{/if}
				<button class="textbtn danger" type="button" onclick={() => (deleteOpen = true)}>
					<Trash2 size={13} /> Delete
				</button>
			</div>
		</div>
	</div>

	{#if playlist.tracks.length}
		<div class="tablewrap playlisttracklist">
			<table class="queuetable">
				<thead>
					<tr>
						<th style="width:38px" aria-label="Reorder"></th>
						<th style="width:42px"><span>#</span></th>
						<th><span>Title</span></th>
						<th class="albumcell"><span>Album</span></th>
						<th class="formatcell"><span>Format</span></th>
						<th style="width:64px;text-align:right"><span>Duration</span></th>
						<th style="width:38px" aria-label="Actions"></th>
					</tr>
				</thead>
				<tbody>
					{#each playlist.tracks as entry, index (entry.entryId)}
						<tr
							class:active={player.current?.id === entry.track.id}
							class:dragging={dragIndex === index}
							class:dropbefore={dropIndex === index}
							draggable="true"
							ondragstart={() => (dragIndex = index)}
							ondragover={(event) => {
								event.preventDefault();
								dropIndex = index;
							}}
							ondrop={(event) => {
								event.preventDefault();
								dropOn(index);
							}}
							ondragend={() => {
								dragIndex = null;
								dropIndex = null;
							}}
							ondblclick={() => playFrom(entry.track, index)}
							oncontextmenu={(event) => openMenu(event, entry.track)}
						>
							<td>
								<span class="queuegrip" aria-hidden="true" title="Drag to reorder">
									<GripVertical size={14} />
								</span>
							</td>
							<td class="numcell">
								<button
									type="button"
									onclick={() => playFrom(entry.track, index)}
									aria-label={`Play ${entry.track.title}`}
									title="Play"
								>
									{index + 1}
								</button>
							</td>
							<td>
								<div class="trackcell">
									<Cover src={entry.track.artworkUrl} alt="" />
									<span class="trackcelltext">
										<span class="tracktitle">{entry.track.title}</span>
										<small>{entry.track.artist}</small>
									</span>
								</div>
							</td>
							<td class="albumcell">
								<span class="muted" style="font-size:10.5px">{entry.track.album}</span>
							</td>
							<td class="formatcell"><span class="badge">{entry.track.format.toUpperCase()}</span></td>
							<td class="durationcell">{formatTime(entry.track.durationSecs)}</td>
							<td>
								<div class="rowactions">
									<div class="reorderbtns">
										<button
											type="button"
											onclick={() => moveEntry(index, index - 1)}
											disabled={index === 0 || reordering}
											aria-label="Move up"
											title="Move up"
										>
											<ChevronUp size={12} />
										</button>
										<button
											type="button"
											onclick={() => moveEntry(index, index + 1)}
											disabled={index === playlist.tracks.length - 1 || reordering}
											aria-label="Move down"
											title="Move down"
										>
											<ChevronDown size={12} />
										</button>
									</div>
									<button
										class="iconbtn"
										type="button"
										onclick={() => ui.openEdit(entry.track)}
										aria-label={`Edit metadata for ${entry.track.title}`}
										title="Edit metadata"
									>
										<Pencil size={13} />
									</button>
									<button
										class="iconbtn"
										type="button"
										onclick={(event) => openMenu(event, entry.track)}
										aria-label={`Actions for ${entry.track.title}`}
										title="Track actions"
									>
										<MoreHorizontal size={13} />
									</button>
									<button
										class="iconbtn"
										type="button"
										onclick={() => removeEntry(entry.entryId)}
										aria-label={`Remove ${entry.track.title}`}
										title="Remove from playlist"
									>
										<Trash2 size={13} />
									</button>
								</div>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{:else}
		<div class="emptystate">
			<ListMusic size={24} />
			<strong>This playlist is empty</strong>
			<span>Add a few tracks to get started.</span>
			<button class="filled" type="button" onclick={openAdd}>
				<Plus size={14} /> Add tracks
			</button>
		</div>
	{/if}
{/if}

<Modal open={addOpen} title="Add tracks" wide onclose={() => (addOpen = false)}>
	<div class="modalbody">
		<div class="searchfield" style="position:relative">
			<Search size={15} style="position:absolute;left:10px;top:50%;transform:translateY(-50%);color:var(--muted)" />
			<input
				bind:value={addQuery}
				oninput={debounceAddSearch}
				placeholder="Search your library…"
				style="padding-left:32px"
				aria-label="Search tracks to add"
			/>
		</div>
		{#if addError}<p class="formerror" role="alert">{addError}</p>{/if}
		<div class="modallist">
			{#if addLoading}
				<p class="loadingline" style="padding:22px">Searching…</p>
			{:else if !addResults.length}
				<p class="muted" style="padding:18px;font-size:11px">No tracks match this search.</p>
			{:else}
				{#each addResults as track (track.id)}
					<button
						type="button"
						class="modallistrow"
						class:chosen={selectedIds.includes(track.id)}
						onclick={() => toggleSelected(track.id)}
					>
						<input
							type="checkbox"
							checked={selectedIds.includes(track.id)}
							readonly
							tabindex="-1"
							style="pointer-events:none"
							aria-label={`Select ${track.title}`}
						/>
						<Cover src={track.artworkUrl} alt="" />
						<span class="listtext">
							<strong>{track.title}</strong>
							<small>{track.artist} · {track.album} · {formatTime(track.durationSecs)}</small>
						</span>
					</button>
				{/each}
			{/if}
		</div>
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (addOpen = false)}>Cancel</button>
			<button class="filled" type="button" onclick={addSelectedTracks} disabled={!selectedIds.length || adding}>
				{adding
					? 'Adding…'
					: selectedIds.length
						? `Add ${selectedIds.length} track${selectedIds.length === 1 ? '' : 's'}`
						: 'Add tracks'}
			</button>
		</div>
	</div>
</Modal>

<Modal open={deleteOpen} title="Delete playlist" onclose={() => (deleteOpen = false)} narrow>
	<div class="modalbody">
		<p style="font-size:12px;color:var(--muted)">
			Delete <strong style="color:var(--text)">{playlist?.name}</strong>? The tracks stay in your library; only the playlist is removed.
		</p>
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (deleteOpen = false)}>Cancel</button>
			<button class="filled" type="button" onclick={deletePlaylist} disabled={deleting} style="background:var(--danger);color:#2a1014">
				<Trash2 size={14} /> {deleting ? 'Deleting…' : 'Delete playlist'}
			</button>
		</div>
	</div>
</Modal>
