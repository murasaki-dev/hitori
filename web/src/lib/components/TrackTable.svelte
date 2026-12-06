<script lang="ts">
	import { ListPlus, Lock, MoreHorizontal, Music, Pause, Play, Trash2 } from 'lucide-svelte';
	import type { Track } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatTime } from '$lib/format';
	import Cover from './Cover.svelte';

	let {
		tracks = [],
		onplay,
		onmenu = (event: MouseEvent, track: Track) => ui.openTrackMenu(track, event),
		showAlbum = true,
		showFormat = true,
		showPlays = true,
		numbered = true,
		selectable = false,
		selected = [],
		onselectionchange,
		showDelete = true,
		showQuickPlay = true,
		q = '',
		ontagclick
	}: {
		tracks: Track[];
		onplay: (track: Track, index: number) => void;
		onmenu?: (event: MouseEvent, track: Track) => void;
		showAlbum?: boolean;
		showFormat?: boolean;
		showPlays?: boolean;
		numbered?: boolean;
		selectable?: boolean;
		selected?: number[];
		onselectionchange?: (ids: number[]) => void;
		/** Show the hover quick-delete action when storage is writable. */
		showDelete?: boolean;
		/** Show hover quick Play / Add-to-queue actions. */
		showQuickPlay?: boolean;
		/** Active search query, used to highlight lyric match snippets. */
		q?: string;
		/** When provided, tag chips filter the library by that tag. */
		ontagclick?: (tag: string) => void;
	} = $props();

	const allSelected = $derived(tracks.length > 0 && tracks.every((track) => selected.includes(track.id)));

	/** Anchor row for Shift+Click range selection. */
	let anchorIndex = $state<number | null>(null);

	// A different list (filter, page, album disc) resets the range anchor.
	$effect(() => {
		void tracks;
		anchorIndex = null;
	});

	type SnippetPart = { text: string; match: boolean };

	function searchTokens(query: string): string[] {
		return [
			...new Set(
				query
					.toLowerCase()
					.split(/\s+/)
					.map((token) => token.replace(/^["'#]+|["']+$/g, '').trim())
					.filter((token) => token.length > 1)
			)
		].slice(0, 8);
	}

	function escapeRegExp(value: string): string {
		return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
	}

	// Split a lyric snippet into safe text/mark parts. Never uses {@html}: the
	// snippet is user/library data and is rendered as escaped text only.
	function snippetParts(snippet: string, query: string): SnippetPart[] {
		const text = snippet.length > 180 ? `${snippet.slice(0, 180).trimEnd()}…` : snippet;
		const tokens = searchTokens(query);
		if (!tokens.length) return [{ text, match: false }];
		const pattern = new RegExp(tokens.map(escapeRegExp).join('|'), 'gi');
		const parts: SnippetPart[] = [];
		let last = 0;
		for (const match of text.matchAll(pattern)) {
			const index = match.index ?? 0;
			if (index > last) parts.push({ text: text.slice(last, index), match: false });
			parts.push({ text: match[0], match: true });
			last = index + match[0].length;
		}
		if (last < text.length) parts.push({ text: text.slice(last), match: false });
		return parts.length ? parts : [{ text, match: false }];
	}

	function toggleAll() {
		anchorIndex = null;
		const visible = new Set(tracks.map((track) => track.id));
		if (allSelected) {
			onselectionchange?.(selected.filter((id) => !visible.has(id)));
			return;
		}
		onselectionchange?.([...new Set([...selected, ...visible])]);
	}

	function toggle(track: Track, index: number) {
		anchorIndex = index;
		onselectionchange?.(
			selected.includes(track.id)
				? selected.filter((id) => id !== track.id)
				: [...selected, track.id]
		);
	}

	/** Shift+Click: select or unselect every row between the anchor and here. */
	function selectRange(index: number) {
		const anchor = anchorIndex;
		if (anchor === null || anchor < 0 || anchor >= tracks.length || !tracks[index]) {
			if (tracks[index]) toggle(tracks[index], index);
			return;
		}
		const start = Math.min(anchor, index);
		const end = Math.max(anchor, index);
		const rangeIds = tracks.slice(start, end + 1).map((track) => track.id);
		const unselect = rangeIds.every((id) => selected.includes(id));
		onselectionchange?.(
			unselect
				? selected.filter((id) => !rangeIds.includes(id))
				: [...new Set([...selected, ...rangeIds])]
		);
		anchorIndex = index;
	}
</script>

<div class="tablewrap">
	<table class="queuetable">
		<thead>
			<tr>
				{#if selectable}
					<th style="width:34px" class="checkcell">
						<input
							type="checkbox"
							checked={allSelected}
							onchange={toggleAll}
							aria-label="Select all tracks"
						/>
					</th>
				{/if}
				<th style="width:42px"><span>{numbered ? '#' : ''}</span></th>
				<th><span>Title</span></th>
				{#if showAlbum}<th class="albumcell"><span>Album</span></th>{/if}
				{#if showFormat}<th class="formatcell"><span>Format</span></th>{/if}
				{#if showPlays}<th style="width:64px"><span>Plays</span></th>{/if}
				<th style="width:64px;text-align:right"><span>Duration</span></th>
				<th style="width:44px" aria-label="Actions"></th>
			</tr>
		</thead>
		<tbody>
			{#each tracks as track, index (track.id + '-' + index)}
				<tr
					class:active={player.current?.id === track.id}
					class:selected={selected.includes(track.id)}
					ondblclick={(event) => {
						if (event.target instanceof Element && event.target.closest('button, input, a')) return;
						onplay(track, index);
					}}
					oncontextmenu={(event) => onmenu(event, track)}
				>
					{#if selectable}
						<td class="checkcell">
							<input
								type="checkbox"
								checked={selected.includes(track.id)}
								onclick={(event) => {
									event.stopPropagation();
									if (event.shiftKey) {
										event.preventDefault();
										selectRange(index);
									}
								}}
								onchange={() => toggle(track, index)}
								aria-label={`Select ${track.title}`}
							/>
						</td>
					{/if}
					<td class="numcell">
						<button
							type="button"
							onclick={() => onplay(track, index)}
							aria-label={`Play ${track.title}`}
							title="Play"
						>
							{#if player.current?.id === track.id}
								{#if player.playing}<Pause size={13} />{:else}<Play size={13} />{/if}
							{:else}
								{numbered ? index + 1 : ''}
							{/if}
						</button>
					</td>
					<td>
						<div class="trackcell">
							<Cover src={track.artworkUrl} alt="" />
							<span class="trackcelltext">
								<span class="tracktitle">
									{#if track.metadataLocked}
										<Lock size={11} class="lockcue" aria-label="Metadata locked" />
									{/if}
									{track.title}
								</span>
								<small>{track.artist}</small>
								{#if track.tags?.length}
									<span class="tagchips compact">
										{#each track.tags.slice(0, 3) as tag (tag)}
											{#if ontagclick}
												<button
													class="tagchip"
													type="button"
													title={`Filter by #${tag}`}
													onclick={(event) => {
														event.stopPropagation();
														ontagclick?.(tag);
													}}
													ondblclick={(event) => event.stopPropagation()}
												>
													<span class="tagchiptext">{tag}</span>
												</button>
											{:else}
												<span class="tagchip static"><span class="tagchiptext">{tag}</span></span>
											{/if}
										{/each}
										{#if track.tags.length > 3}
											<span class="tagchip more">+{track.tags.length - 3}</span>
										{/if}
									</span>
								{/if}
								{#if track.lyricSnippet}
									<span class="lyricsnippet" title={track.lyricSnippet}>
										<Music size={10} aria-hidden="true" />
										<span class="lyricsnippettext">
											{#each snippetParts(track.lyricSnippet, q) as part, index (index)}
												{#if part.match}<mark>{part.text}</mark>{:else}{part.text}{/if}
											{/each}
										</span>
									</span>
								{/if}
							</span>
						</div>
					</td>
					{#if showAlbum}
						<td class="albumcell">
							<span style="font-size:11px;color:var(--muted);display:block;max-width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">
								{track.album || '—'}
							</span>
						</td>
					{/if}
					{#if showFormat}
						<td class="formatcell">
							<span class="badge">{track.format.toUpperCase()}</span>
						</td>
					{/if}
					{#if showPlays}
						<td class="tabular muted" style="font-size:10.5px">{track.playCount}</td>
					{/if}
					<td class="durationcell">{formatTime(track.durationSecs)}</td>
					<td>
						<div class="rowactions">
							{#if showQuickPlay !== false}
								<button
									class="iconbtn"
									type="button"
									onclick={(event) => {
										event.stopPropagation();
										onplay(track, index);
									}}
									aria-label={`Play ${track.title} now`}
									title="Play now"
								>
									<Play size={13} />
								</button>
								<button
									class="iconbtn"
									type="button"
									onclick={(event) => {
										event.stopPropagation();
										player.addToQueue(track);
									}}
									aria-label={`Add ${track.title} to queue`}
									title="Add to queue"
								>
									<ListPlus size={13} />
								</button>
							{/if}
							{#if showDelete && libraryStore.writable}
								<button
									class="iconbtn rowdelete"
									type="button"
									onclick={(event) => {
										event.stopPropagation();
										ui.openDeleteTracks([track]);
									}}
									aria-label={`Delete ${track.title}`}
									title="Delete from library…"
								>
									<Trash2 size={14} />
								</button>
							{/if}
							<button
								class="iconbtn"
								type="button"
								onclick={(event) => onmenu(event, track)}
								aria-label={`Actions for ${track.title}`}
								title="Track actions"
							>
								<MoreHorizontal size={15} />
							</button>
						</div>
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
</div>
