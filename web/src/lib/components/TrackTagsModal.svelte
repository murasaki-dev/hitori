<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { Loader2, Tag } from 'lucide-svelte';
	import { api, type Track } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import Modal from './Modal.svelte';
	import TagChipInput from './TagChipInput.svelte';

	let {
		target,
		onclose
	}: {
		target: { track: Track } | { trackIds: number[] };
		onclose: () => void;
	} = $props();

	const single = $derived('track' in target ? target.track : null);
	const trackIds = $derived('trackIds' in target ? target.trackIds : []);

	const initialTags = untrack(() => ('track' in target ? [...(target.track.tags ?? [])] : []));
	let tags = $state<string[]>([...initialTags]);
	let addTags = $state<string[]>([]);
	let removeTags = $state<string[]>([]);
	let suggestions = $state<string[]>([]);
	let loading = $state(true);
	let saving = $state(false);
	let error = $state('');

	const canSave = $derived(
		!saving &&
			(single
				? !sameTags(tags, initialTags)
				: addTags.length > 0 || removeTags.length > 0)
	);

	function sameTags(a: string[], b: string[]): boolean {
		return a.length === b.length && a.every((tag, index) => tag === b[index]);
	}

	onMount(() => {
		void loadSuggestions();
	});

	async function loadSuggestions() {
		let fetched: string[] = [];
		try {
			fetched = (await api.tags()).tags.map((entry) => entry.tag);
		} catch {
			// Older servers may not expose /api/tags yet; the library snapshot still works.
		}
		const merged = [...fetched, ...(libraryStore.status?.tags ?? [])];
		suggestions = [...new Set(merged.filter(Boolean))];
		loading = false;
	}

	async function save() {
		if (!canSave) return;
		saving = true;
		error = '';
		try {
			if (single) {
				await api.setTrackTags(single.id, tags);
				toast.success('Search tags updated');
			} else {
				// Add wins if the same tag appears in both lists, so the intent is deterministic.
				const lowered = new Set(addTags.map((tag) => tag.toLowerCase()));
				const remove = removeTags.filter((tag) => !lowered.has(tag.toLowerCase()));
				await api.batchTrackTags({ trackIds, add: addTags, remove });
				toast.success(
					`Search tags updated on ${trackIds.length} track${trackIds.length === 1 ? '' : 's'}`
				);
			}
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not save these tags';
		} finally {
			saving = false;
		}
	}
</script>

<Modal
	open
	title={single ? 'Search tags' : `Tag ${trackIds.length} track${trackIds.length === 1 ? '' : 's'}`}
	onclose={onclose}
	wide
>
	<form
		class="modalbody"
		onsubmit={(event) => {
			event.preventDefault();
			void save();
		}}
	>
		{#if single}
			<p class="muted" style="font-size:11px;margin:0 0 10px">
				<strong>{single.title}</strong> — {single.artist}. Type <code>#tag</code> in library search to
				find it instantly.
			</p>
			<TagChipInput
				bind:tags
				{suggestions}
				label="Search tags"
				placeholder="Add a tag and press Enter…"
				ariaLabel={`Search tags for ${single.title}`}
			/>
		{:else}
			<p class="muted" style="font-size:11px;margin:0 0 10px">
				{trackIds.length} tracks selected. Tags are added or removed on every selected track.
			</p>
			<div style="display:flex;flex-direction:column;gap:12px">
				<TagChipInput
					bind:tags={addTags}
					{suggestions}
					label="Add tags"
					placeholder="Tags to add…"
					ariaLabel="Tags to add to selected tracks"
				/>
				<TagChipInput
					bind:tags={removeTags}
					{suggestions}
					label="Remove tags"
					placeholder="Tags to remove…"
					ariaLabel="Tags to remove from selected tracks"
				/>
			</div>
		{/if}

		{#if loading}
			<p class="muted" style="font-size:10.5px;margin:8px 0 0">Loading tag suggestions…</p>
		{/if}
		{#if error}<p class="formerror" role="alert">{error}</p>{/if}

		<div class="modalfoot">
			<button class="outlined" type="button" onclick={onclose}>Cancel</button>
			<button class="filled" disabled={!canSave}>
				{#if saving}<Loader2 size={13} class="spin" />{:else}<Tag size={13} />{/if}
				{saving ? 'Saving…' : 'Save tags'}
			</button>
		</div>
	</form>
</Modal>
