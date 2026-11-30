<script lang="ts">
	import { AlertTriangle, Loader2, Trash2 } from 'lucide-svelte';
	import { api, type Track } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import Cover from './Cover.svelte';
	import Modal from './Modal.svelte';

	let { tracks, onclose }: { tracks: Track[]; onclose: () => void } = $props();

	let busy = $state(false);
	let error = $state('');

	const single = $derived(tracks.length === 1 ? tracks[0] : null);
	const previewTracks = $derived(tracks.slice(0, 8));
	const extraCount = $derived(Math.max(0, tracks.length - 8));

	function requestClose() {
		if (!busy) onclose();
	}

	async function confirmDelete() {
		if (busy || !tracks.length) return;
		busy = true;
		error = '';
		try {
			if (single) {
				const result = await api.deleteTrack(single.id);
				if (!result.deleted) {
					error = 'The server did not delete this track';
					return;
				}
				player.removeTracksByIds([single.id]);
				toast.success(
					result.fileDeleted
						? `Deleted “${single.title}”`
						: `Removed “${single.title}” from library (file already missing)`
				);
			} else {
				const ids = tracks.map((track) => track.id);
				const result = await api.batchDeleteTracks(ids);
				const deletedIds = result.deletedIds ?? [];
				const notFoundIds = result.notFoundIds ?? [];
				const failedItems = result.failed ?? [];
				const deletedCount = result.deletedCount ?? deletedIds.length;
				const removeFromPlayer = [...deletedIds, ...notFoundIds];
				if (removeFromPlayer.length) player.removeTracksByIds(removeFromPlayer);

				if (failedItems.length > 0) {
					if (deletedCount > 0) {
						toast.push(
							`Deleted ${deletedCount} of ${ids.length} tracks · ${failedItems.length} failed`
						);
					} else {
						error = failedItems[0]?.error || 'No tracks could be deleted';
						return;
					}
				} else if (deletedCount > 0) {
					const suffix = notFoundIds.length
						? ` (${notFoundIds.length} already gone)`
						: '';
					toast.success(
						`Deleted ${deletedCount} track${deletedCount === 1 ? '' : 's'}${suffix}`
					);
				} else if (notFoundIds.length > 0) {
					toast.push(
						`${notFoundIds.length} track${notFoundIds.length === 1 ? ' was' : 's were'} already removed`
					);
				}
			}
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not delete';
		} finally {
			busy = false;
		}
	}
</script>

<Modal
	open
	title={single ? 'Delete track?' : `Delete ${tracks.length} tracks?`}
	onclose={requestClose}
>
	<div class="modalbody">
		<div class="notice deletewarning" role="alert">
			<AlertTriangle size={16} />
			<span>
				This permanently deletes the audio file and its <code>.lrc</code> lyrics from storage, and
				removes {single ? 'the track' : 'these tracks'} from Hitori and every playlist. This cannot
				be undone.
			</span>
		</div>

		{#if single}
			<div class="deletesingle">
				<div class="deletethumb">
					<Cover src={single.artworkUrl} alt="" />
				</div>
				<div class="deletemeta">
					<strong>{single.title}</strong>
					<small>{single.artist}</small>
					<code class="mono deletepath" title={single.relPath}>{single.relPath}</code>
				</div>
			</div>
		{:else}
			<div class="deletelist" role="list" aria-label="Tracks to delete">
				{#each previewTracks as track (track.id)}
					<div class="deleterow" role="listitem">
						<div class="deletethumb small">
							<Cover src={track.artworkUrl} alt="" />
						</div>
						<span class="deleterowtext">
							<strong>{track.title}</strong>
							<small>{track.artist}</small>
						</span>
					</div>
				{/each}
			</div>
			{#if extraCount > 0}
				<p class="muted deleteextra">
					…and {extraCount} more track{extraCount === 1 ? '' : 's'}
				</p>
			{/if}
		{/if}

		{#if error}<p class="formerror" role="alert">{error}</p>{/if}

		<div class="modalfoot">
			<button class="outlined" type="button" onclick={requestClose} disabled={busy}>Cancel</button>
			<button class="filled dangerfilled" type="button" onclick={confirmDelete} disabled={busy}>
				{#if busy}<Loader2 size={13} class="spin" />{:else}<Trash2 size={13} />{/if}
				{busy ? 'Deleting…' : single ? 'Delete permanently' : `Delete ${tracks.length} tracks`}
			</button>
		</div>
	</div>
</Modal>
