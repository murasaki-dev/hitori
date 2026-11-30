<script lang="ts">
	import { onMount } from 'svelte';
	import {
		AlertTriangle,
		ArrowRight,
		FolderTree,
		Loader2,
		MoveRight,
		X
	} from 'lucide-svelte';
	import {
		api,
		type BatchOrganizeItem,
		type BatchOrganizeResult
	} from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import Modal from './Modal.svelte';

	let { trackIds, onclose }: { trackIds: number[]; onclose: () => void } = $props();

	let result = $state<BatchOrganizeResult | null>(null);
	let loading = $state(true);
	let applying = $state(false);
	let error = $state('');
	let template = $state(settingsStore.value.organizeTemplate);
	let prune = $state(settingsStore.value.pruneEmptyDirs);
	let selectedIds = $state<number[]>([]);

	const writable = $derived(libraryStore.status?.libraryWritable ?? result?.writable ?? false);
	const readyItems = $derived(
		(result?.items ?? []).filter(
			(item) =>
				!item.error && !item.unchanged && !item.collision && item.fromRelPath && item.toRelPath
		)
	);
	const selectedReady = $derived(
		selectedIds.filter((id) =>
			readyItems.some((item) => item.trackId === id)
		)
	);

	onMount(() => {
		void initialise();
	});

	async function initialise() {
		if (!settingsStore.loaded) await settingsStore.load();
		template = settingsStore.value.organizeTemplate;
		prune = settingsStore.value.pruneEmptyDirs;
		await runPreview();
	}

	async function runPreview() {
		loading = true;
		error = '';
		try {
			const next = await api.organizeBatch({
				trackIds,
				template,
				dryRun: true,
				pruneEmptyDirs: prune
			});
			result = next;
			selectedIds = next.items
				.filter(
					(item) =>
						!item.error && !item.unchanged && !item.collision && item.fromRelPath && item.toRelPath
				)
				.map((item) => item.trackId);
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not build the organize preview';
			result = null;
		} finally {
			loading = false;
		}
	}

	function itemStatus(item: BatchOrganizeItem) {
		if (item.error) return { label: 'Error', cls: 'danger' };
		if (item.collision) return { label: 'Collision', cls: 'warn' };
		if (item.unchanged) return { label: 'Unchanged', cls: '' };
		return { label: 'Ready', cls: 'ok' };
	}

	function canSelect(item: BatchOrganizeItem) {
		return !item.error && !item.unchanged && !item.collision;
	}

	function toggleItem(item: BatchOrganizeItem) {
		if (!canSelect(item)) return;
		selectedIds = selectedIds.includes(item.trackId)
			? selectedIds.filter((id) => id !== item.trackId)
			: [...selectedIds, item.trackId];
	}

	function toggleAll() {
		selectedIds =
			selectedReady.length === readyItems.length ? [] : readyItems.map((item) => item.trackId);
	}

	async function applyMoves() {
		if (!selectedReady.length || !writable || applying) return;
		applying = true;
		error = '';
		try {
			const next = await api.organizeBatch({
				trackIds: selectedReady,
				template,
				dryRun: false,
				pruneEmptyDirs: prune
			});
			const moved = next.items.filter((item) => item.moved).length;
			const failed = next.items.filter((item) => item.error).length;
			if (moved) toast.success(`Moved ${moved} file${moved === 1 ? '' : 's'}`);
			if (failed) toast.push(`${failed} file${failed === 1 ? '' : 's'} could not be moved`);
			if (!moved && !failed) toast.push('No files needed moving');
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not move these files';
		} finally {
			applying = false;
		}
	}

	function togglePrune() {
		prune = !prune;
		void runPreview();
	}
</script>

<Modal open bare cls="workflow-modal organize-modal" onclose={onclose}>
	<header class="workflow-head organize-head">
		<div class="workflow-eyebrow">
			<span>ORGANIZE FILES</span>
			<button class="iconbtn" type="button" onclick={onclose} aria-label="Close organizer">
				<X size={17} />
			</button>
		</div>
		<div class="organize-headrow">
			<div style="min-width:0">
				<h2>Organize files</h2>
				<p class="muted" style="font-size:11px;margin:2px 0 0">
					{trackIds.length} selected track{trackIds.length === 1 ? '' : 's'}
				</p>
			</div>
			<span class="pill mono organize-template" title={template}>{template}</span>
			<span class="badge {writable ? 'ok' : 'warn'}">
				{writable ? '/music · Writable' : '/music · Read-only (:ro)'}
			</span>
		</div>
	</header>

	<div class="workflow-scroll organize-scroll">
		{#if !writable}
			<div class="notice">
				<AlertTriangle size={15} />
				<span>Music folder is mounted read-only. The preview is available, but moving files is disabled.</span>
			</div>
		{/if}
		{#if error}<p class="formerror" role="alert">{error}</p>{/if}

		{#if loading}
			<div class="loadingline"><Loader2 size={15} class="spin" /> Building move preview…</div>
		{:else if result?.items?.length}
			<div class="organizetable" role="table" aria-label="File move preview">
				<div class="organizetherow" role="row">
					<span role="columnheader">
						<input
							type="checkbox"
							checked={selectedReady.length > 0 && selectedReady.length === readyItems.length}
							onchange={toggleAll}
							aria-label="Select all ready moves"
						/>
					</span>
					<span role="columnheader">Current path</span>
					<span role="columnheader">Target path</span>
					<span role="columnheader" style="text-align:right">Status</span>
				</div>
				{#each result.items as item (item.trackId)}
					<div class="organizerow" role="row" class:disabled={!canSelect(item)}>
						<span role="cell">
							<input
								type="checkbox"
								checked={selectedIds.includes(item.trackId)}
								disabled={!canSelect(item)}
								onchange={() => toggleItem(item)}
								aria-label={`Include ${item.fromRelPath ?? `track ${item.trackId}`}`}
							/>
						</span>
						<span class="mono muted" role="cell" title={item.fromRelPath}>
							{item.fromRelPath ?? `Track ${item.trackId}`}
							{#if item.sidecars?.length}<small class="sidecar">+{item.sidecars.length} sidecar(s)</small>{/if}
						</span>
						<span class="mono path-to" role="cell" title={item.toRelPath}>
							{#if item.toRelPath}
								<span class="arrow"><ArrowRight size={11} /></span>{item.toRelPath}
							{:else}
								<span class="muted">{item.error ?? 'No target path'}</span>
							{/if}
						</span>
						<span role="cell" style="text-align:right">
							<span class="badge {itemStatus(item).cls}">{itemStatus(item).label}</span>
						</span>
					</div>
				{/each}
			</div>
		{:else}
			<div class="emptystate" style="border:0">
				<FolderTree size={22} />
				<strong>No files to organize</strong>
				<span>Choose tracks with a recognizable album and title first.</span>
			</div>
		{/if}
	</div>

	<footer class="organize-footer">
		<div class="organize-summary">
			<button
				class="switch"
				class:on={prune}
				type="button"
				onclick={togglePrune}
				disabled={!writable}
				aria-pressed={prune}
				aria-label="Prune empty folders after move"
			></button>
			<span>Prune empty folders</span>
			<span class="muted" style="margin-left:auto">
				{selectedReady.length} file{selectedReady.length === 1 ? '' : 's'} to move ·
				{result?.unchangedCount ?? 0} unchanged ·
				{result?.collisionCount ?? 0} collision{(result?.collisionCount ?? 0) === 1 ? '' : 's'} skipped
			</span>
		</div>
		<div class="organize-actions">
			<button class="outlined" type="button" onclick={onclose}>Cancel</button>
			<button
				class="filled"
				type="button"
				onclick={applyMoves}
				disabled={!writable || !selectedReady.length || applying}
			>
				{#if applying}<Loader2 size={14} class="spin" />{:else}<MoveRight size={14} />{/if}
				{applying ? 'Moving…' : `Apply ${selectedReady.length} Move${selectedReady.length === 1 ? '' : 's'}`}
			</button>
		</div>
	</footer>
</Modal>
