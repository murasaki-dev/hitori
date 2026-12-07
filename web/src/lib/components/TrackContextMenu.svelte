<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { goto } from '$app/navigation';
	import {
		ArrowUpRight,
		Bookmark,
		Disc3,
		FileText,
		Info,
		ListMusic,
		ListPlus,
		Pencil,
		Play,
		RefreshCw,
		SkipForward,
		Sparkles,
		Tag,
		Trash2,
		User
	} from 'lucide-svelte';
	import { api, type Track } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';

	interface PlaylistRow {
		id: number;
		name: string;
		entryIds: number[];
		checked: boolean;
		busy: boolean;
	}

	let {
		x,
		y,
		track,
		onclose,
		oninfo,
		onaddplaylist,
		onchanged
	}: {
		x: number;
		y: number;
		track: Track;
		onclose: () => void;
		oninfo: (track: Track) => void;
		onaddplaylist: (track: Track) => void;
		onchanged?: () => void;
	} = $props();

	let menu = $state<HTMLDivElement | null>(null);
	let width = $state(0);
	let height = $state(0);
	let viewportW = $state(typeof window !== 'undefined' ? window.innerWidth : 1280);
	let viewportH = $state(typeof window !== 'undefined' ? window.innerHeight : 800);
	let measured = $state(false);
	let memberships = $state<PlaylistRow[]>([]);

	// Anchor at the pointer, then flip/clamp using the menu's real footprint.
	const position = $derived.by(() => {
		const w = width || 240;
		const h = height || 0;
		let left = x;
		let top = y;
		if (left + w > viewportW - 8) left = x - w;
		if (top + h > viewportH - 8) top = y - h;
		left = Math.max(8, Math.min(left, Math.max(8, viewportW - w - 8)));
		top = Math.max(8, Math.min(top, Math.max(8, viewportH - h - 8)));
		return { left, top };
	});

	async function measure() {
		await tick();
		if (!menu) return;
		width = menu.offsetWidth;
		height = menu.offsetHeight;
		viewportW = window.innerWidth;
		viewportH = window.innerHeight;
		measured = true;
	}

	// A resized viewport invalidates the anchor, so dismiss instead of guessing.
	function onResize() {
		onclose();
	}

	// `scroll` does not bubble, so listen in the capture phase and only close
	// for scrolling inside the page content (not this menu's own list).
	function onScroll(event: Event) {
		const target = event.target as Node | null;
		const content = document.querySelector('.content');
		if (content && target && (target === content || content.contains(target))) onclose();
	}

	function onKeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			onclose();
		}
	}

	$effect(() => {
		const trackId = track.id;
		let cancelled = false;
		memberships = [];
		void api
			.trackPlaylists(trackId)
			.then((res) => {
				if (cancelled) return;
				memberships = res.playlists.map((p) => ({
					id: p.id,
					name: p.name,
					entryIds: [...p.entryIds],
					checked: true,
					busy: false
				}));
				void measure();
			})
			.catch(() => {
				if (!cancelled) memberships = [];
			});
		return () => {
			cancelled = true;
		};
	});

	onMount(() => {
		void measure();
		window.addEventListener('resize', onResize);
		window.addEventListener('keydown', onKeydown);
		window.addEventListener('scroll', onScroll, true);
		requestAnimationFrame(() => menu?.querySelector<HTMLButtonElement>('button')?.focus());
		return () => {
			window.removeEventListener('resize', onResize);
			window.removeEventListener('keydown', onKeydown);
			window.removeEventListener('scroll', onScroll, true);
		};
	});

	function keydown(event: KeyboardEvent) {
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		event.preventDefault();
		const buttons = Array.from(menu?.querySelectorAll<HTMLButtonElement>('button') ?? []).filter(
			(button) => !button.disabled
		);
		if (!buttons.length) return;
		const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
		const next = (current + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length;
		buttons[next]?.focus();
	}

	function act(action: () => void) {
		action();
		onclose();
	}

	function goAlbum() {
		if (!track.album?.trim()) return;
		const albumArtist = track.albumArtist || track.artist;
		act(() => {
			player.expanded = false;
			void goto(
				`/library?tab=albums&album=${encodeURIComponent(track.album)}&albumArtist=${encodeURIComponent(albumArtist)}`
			);
		});
	}

	function goArtist() {
		if (!track.artist?.trim()) return;
		act(() => {
			player.expanded = false;
			void goto(`/library?tab=artists&artist=${encodeURIComponent(track.artist)}`);
		});
	}

	function goPlaylist(playlistId: number) {
		act(() => {
			player.expanded = false;
			void goto(`/playlists/${playlistId}`);
		});
	}

	async function togglePlaylist(row: PlaylistRow) {
		if (row.busy) return;
		row.busy = true;
		try {
			if (row.checked) {
				for (const entryId of row.entryIds) {
					await api.removePlaylistEntry(row.id, entryId);
				}
				row.entryIds = [];
				row.checked = false;
				void libraryStore.refreshPlaylists();
				onchanged?.();
				toast.push(`Removed from "${row.name}"`);
			} else {
				const detail = await api.addPlaylistTracks(row.id, [track.id]);
				row.entryIds = detail.tracks
					.filter((entry) => entry.track.id === track.id)
					.map((entry) => entry.entryId);
				row.checked = true;
				void libraryStore.refreshPlaylists();
				onchanged?.();
				toast.success(`Added to "${row.name}"`);
			}
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not update playlist');
		} finally {
			row.busy = false;
		}
	}

	async function saveForLater() {
		act(() => {
			void api
				.saveForLater(track.id)
				.then((result) => {
					void libraryStore.refreshPlaylists();
					onchanged?.();
					if (result.saved) {
						toast.success(`Saved to "${result.playlistName}"`);
					} else {
						toast.push(`Removed from "${result.playlistName}"`);
					}
				})
				.catch((error) =>
					toast.error(error instanceof Error ? error.message : 'Could not update Saved for Later')
				);
		});
	}

	async function refreshArtwork() {
		act(() => {
			void api
				.refreshArtwork(track.id)
				.then((result) => {
					toast.success(result.found ? 'Artwork refreshed' : 'No artwork found');
					onchanged?.();
				})
				.catch((error) => toast.error(error instanceof Error ? error.message : 'Could not refresh artwork'));
		});
	}

	async function refreshLyrics() {
		act(() => {
			void api
				.refreshLyrics(track.id)
				.then((result) => {
					toast.success(result.found ? 'Lyrics refreshed' : 'No lyrics found');
					onchanged?.();
				})
				.catch((error) => toast.error(error instanceof Error ? error.message : 'Could not refresh lyrics'));
		});
	}
</script>

<button
	class="contextscrim"
	type="button"
	aria-label="Close menu"
	onclick={onclose}
	oncontextmenu={(event) => {
		event.preventDefault();
		onclose();
	}}
></button>
<div
	class="contextmenu"
	role="menu"
	aria-label={`Actions for ${track.title}`}
	tabindex="-1"
	style:left="{position.left}px"
	style:top="{position.top}px"
	style:visibility={measured ? 'visible' : 'hidden'}
	bind:this={menu}
	onkeydown={keydown}
>
	<span class="menutitle">{track.title} — {track.artist}</span>
	<button type="button" role="menuitem" onclick={() => act(() => player.playTracks([track]))}>
		<Play size={14} /> Play now
	</button>
	<button
		type="button"
		role="menuitem"
		onclick={() => act(() => player.addNext(track))}
	>
		<SkipForward size={14} /> Play next
	</button>
	<button
		type="button"
		role="menuitem"
		onclick={() => act(() => player.addToQueue(track))}
	>
		<ListPlus size={14} /> Add to queue
	</button>
	<div class="menuseparator"></div>
	<button type="button" role="menuitem" onclick={() => act(() => ui.openRecognize(track))}>
		<Sparkles size={14} /> Recognize / Match…
	</button>
	<button type="button" role="menuitem" onclick={() => act(() => ui.openEdit(track))}>
		<Pencil size={14} /> Edit metadata &amp; file…
	</button>
	<button type="button" role="menuitem" onclick={() => act(() => ui.openTrackTags(track))}>
		<Tag size={14} /> Search tags…
	</button>
	<div class="menuseparator"></div>
	<button type="button" role="menuitem" onclick={saveForLater}>
		<Bookmark size={14} /> Save for later
	</button>
	<button type="button" role="menuitem" onclick={() => act(() => onaddplaylist(track))}>
		<ListMusic size={14} /> Add to playlist…
	</button>
	{#if memberships.length}
		<span class="menusectionlabel">In playlists</span>
		{#each memberships as row (row.id)}
			<div class="menuplaylistrow" class:removed={!row.checked}>
				<label
					class="menuplaylistcheck"
					title={row.checked ? `Remove from ${row.name}` : `Add back to ${row.name}`}
				>
					<input
						type="checkbox"
						checked={row.checked}
						disabled={row.busy}
						aria-label={row.checked ? `Remove from ${row.name}` : `Add to ${row.name}`}
						onchange={() => void togglePlaylist(row)}
					/>
				</label>
				<button
					class="menuplaylistjump"
					type="button"
					role="menuitem"
					onclick={() => goPlaylist(row.id)}
					title={`Open playlist ${row.name}`}
				>
					<span class="menuplaylistname">{row.name}</span>
					<ArrowUpRight size={13} />
				</button>
			</div>
		{/each}
	{/if}
	<button type="button" role="menuitem" disabled={!track.album?.trim()} onclick={goAlbum}>
		<Disc3 size={14} /> Go to album
	</button>
	<button type="button" role="menuitem" disabled={!track.artist?.trim()} onclick={goArtist}>
		<User size={14} /> Go to artist
	</button>
	<div class="menuseparator"></div>
	<button type="button" role="menuitem" onclick={() => act(refreshArtwork)}>
		<RefreshCw size={14} /> Refresh artwork
	</button>
	<button type="button" role="menuitem" onclick={() => act(refreshLyrics)}>
		<FileText size={14} /> Refresh lyrics
	</button>
	<button type="button" role="menuitem" onclick={() => act(() => oninfo(track))}>
		<Info size={14} /> Track info
	</button>
	<div class="menuseparator"></div>
	<button
		class="danger"
		type="button"
		role="menuitem"
		disabled={!libraryStore.writable}
		title={libraryStore.writable
			? 'Delete the audio file and lyrics from storage'
			: 'Library storage is read-only'}
		onclick={() => act(() => ui.openDeleteTracks([track]))}
	>
		<Trash2 size={14} /> Delete from library…
	</button>
</div>
