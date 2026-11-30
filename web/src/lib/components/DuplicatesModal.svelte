<script lang="ts">
	import { Layers, Loader2, Play, Trash2, TriangleAlert } from 'lucide-svelte';
	import {
		api,
		type DuplicateTrack,
		type DuplicatesResponse
	} from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatBitrate, formatBytes, formatCount, formatTime } from '$lib/format';
	import Modal from './Modal.svelte';

	let { open = false, onclose }: { open?: boolean; onclose: () => void } = $props();

	let loading = $state(false);
	let error = $state('');
	let data = $state<DuplicatesResponse | null>(null);
	let selectedIds = $state<number[]>([]);

	let lastVersion = ui.dataVersion;
	let wasOpen = false;
	let loadVersion = 0;

	const groups = $derived(data?.groups ?? []);
	const allTracks = $derived(groups.flatMap((group) => group.tracks));
	const trackById = $derived(new Map(allTracks.map((track) => [track.id, track])));
	const suggestedIds = $derived(
		data?.suggestedDeleteIds?.length
			? data.suggestedDeleteIds
			: groups.flatMap((group) =>
					group.suggestedDeleteIds?.length
						? group.suggestedDeleteIds
						: group.tracks.filter((track) => !track.recommendedKeep).map((track) => track.id)
				)
	);
	const selectedTracks = $derived(
		selectedIds
			.map((id) => trackById.get(id))
			.filter((track): track is DuplicateTrack => Boolean(track))
	);
	const duplicateFiles = $derived(
		data?.duplicateTrackCount ??
			data?.duplicateFiles ??
			groups.reduce((sum, group) => sum + Math.max(0, group.tracks.length - 1), 0)
	);
	const reclaimable = $derived(
		data?.reclaimableBytes ?? groups.reduce((sum, group) => sum + group.reclaimableBytes, 0)
	);

	$effect(() => {
		const isOpen = open;
		const version = ui.dataVersion;
		if (isOpen && (!wasOpen || version !== lastVersion)) {
			lastVersion = version;
			void load();
		}
		wasOpen = isOpen;
	});

	async function load() {
		const version = ++loadVersion;
		loading = true;
		error = '';
		try {
			const response = await api.duplicates();
			if (version !== loadVersion) return;
			data = response;
			const suggested = response.suggestedDeleteIds?.length
				? response.suggestedDeleteIds
				: response.groups.flatMap((group) =>
						group.suggestedDeleteIds?.length
							? group.suggestedDeleteIds
							: group.tracks.filter((track) => !track.recommendedKeep).map((track) => track.id)
					);
			selectedIds = [...new Set(suggested)];
		} catch (caught) {
			if (version !== loadVersion) return;
			data = null;
			selectedIds = [];
			error = (caught instanceof Error && caught.message) || 'Could not scan for duplicates';
		} finally {
			if (version === loadVersion) loading = false;
		}
	}

	function toggleTrack(id: number) {
		selectedIds = selectedIds.includes(id)
			? selectedIds.filter((item) => item !== id)
			: [...selectedIds, id];
	}

	function selectAllSuggested() {
		selectedIds = [...new Set(suggestedIds)];
	}

	function clearSelection() {
		selectedIds = [];
	}

	function deleteSelected() {
		if (!libraryStore.writable || !selectedTracks.length) return;
		ui.openDeleteTracks(selectedTracks);
	}
</script>

<Modal open={open} title="Duplicate songs" onclose={onclose} wide>
	<div class="modalbody">
		{#if loading || (!data && !error)}
			<div class="loadingline" role="status">
				<Loader2 size={15} class="spin" />
				{data ? 'Refreshing duplicate results.' : 'Scanning for duplicates.'}
			</div>
		{:else if error}
			<div class="notice" role="alert">
				<TriangleAlert size={16} />
				<span>{error}</span>
				<button class="textbtn" type="button" style="margin-left:auto" onclick={load}>
					<Layers size={12} /> Retry
				</button>
			</div>
		{:else if data && groups.length}
			<div class="dupsummary">
				<div class="dupsummarypills">
					<span class="pill">{formatCount(groups.length)} groups</span>
					<span class="pill">{formatCount(duplicateFiles)} duplicate files</span>
					<span class="pill accent">{formatBytes(reclaimable)} reclaimable</span>
				</div>
				<div class="dupactions">
					<button class="outlined" type="button" onclick={selectAllSuggested}>
						Select all suggested
					</button>
					<button
						class="textbtn"
						type="button"
						onclick={clearSelection}
						disabled={!selectedIds.length}
					>
						Clear
					</button>
					<button
						class="filled dangerfilled"
						type="button"
						onclick={deleteSelected}
						disabled={!libraryStore.writable || !selectedIds.length}
						title={!libraryStore.writable
							? 'Library storage is read-only'
							: 'Delete the selected duplicate files'}
					>
						<Trash2 size={13} /> Delete {selectedIds.length} selected
					</button>
				</div>
			</div>

			<div class="dupgroups" role="list" aria-label="Duplicate groups">
				{#each groups as group, groupIndex (group.key ?? group.id ?? groupIndex)}
					<section class="dupgroup" role="listitem">
						<header class="dupgrouphead">
							<span class="badge warn">{group.reason}</span>
							<span class="pill">{formatBytes(group.reclaimableBytes)} reclaimable</span>
							<span class="muted">
								{group.tracks.length} cop{group.tracks.length === 1 ? 'y' : 'ies'}
							</span>
						</header>
						<div class="dupgrouptracks">
							{#each group.tracks as track (track.id)}
								<div class="duptrack" class:selected={selectedIds.includes(track.id)}>
									<input
										type="checkbox"
										checked={selectedIds.includes(track.id)}
										onchange={() => toggleTrack(track.id)}
										aria-label={`Select ${track.title} at ${track.relPath}`}
									/>
									<div class="duptrackinfo">
										<span class="duptitlerow">
											<strong>{track.title}</strong>
											{#if track.recommendedKeep}<span class="badge ok">Keep</span>{/if}
											{#each track.qualityNotes ?? [] as note (note)}
												<span class="pill">{note}</span>
											{/each}
										</span>
										<small>{track.artist} · {track.relPath}</small>
									</div>
									<span class="dupmeta">
										<span class="badge">{track.format.toUpperCase()}</span>
										{#if track.bitrate}<span class="pill">{formatBitrate(track.bitrate)}</span>{/if}
										<span class="pill">{formatBytes(track.sizeBytes)}</span>
										<span class="pill">{formatTime(track.durationSecs)}</span>
									</span>
									<button
										class="iconbtn"
										type="button"
										onclick={() => player.playTrack(track)}
										aria-label={`Play ${track.title}`}
										title="Play"
									>
										<Play size={13} />
									</button>
								</div>
							{/each}
						</div>
					</section>
				{/each}
			</div>
		{:else}
			<div class="emptystate" style="border:0">
				<Layers size={24} />
				<strong>No duplicate songs found</strong>
				<span>Your library looks tidy.</span>
			</div>
		{/if}
	</div>
</Modal>

<style>
	.dupgroup {
		flex-shrink: 0;
	}
</style>
