<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { goto } from '$app/navigation';
	import {
		ExternalLink,
		FolderTree,
		ListMusic,
		ListPlus,
		Play,
		Shuffle,
		Trash2,
		User
	} from 'lucide-svelte';
	import { api, type Album, type Track } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';

	let {
		x,
		y,
		album,
		onclose
	}: {
		x: number;
		y: number;
		album: Album;
		onclose: () => void;
	} = $props();

	let menu = $state<HTMLDivElement | null>(null);
	let width = $state(0);
	let height = $state(0);
	let viewportW = $state(typeof window !== 'undefined' ? window.innerWidth : 1280);
	let viewportH = $state(typeof window !== 'undefined' ? window.innerHeight : 800);
	let measured = $state(false);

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

	function onResize() {
		onclose();
	}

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

	async function loadTracks(): Promise<Track[]> {
		const result = await api.tracks({
			album: album.album,
			albumArtist: album.albumArtist,
			sort: 'default',
			limit: 500
		});
		return result.tracks;
	}

	async function withTracks(action: (tracks: Track[]) => void) {
		try {
			const tracks = await loadTracks();
			if (!tracks.length) {
				toast.error('This album has no tracks');
				return;
			}
			action(tracks);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not load this album');
		}
	}

	function playAlbum() {
		act(() => void withTracks((tracks) => void player.playTracks(tracks, 0)));
	}

	function shuffleAlbum() {
		act(() => void withTracks((tracks) => void player.playShuffled(tracks)));
	}

	function queueAlbum() {
		act(() => void withTracks((tracks) => player.addToQueue(tracks)));
	}

	function openAlbum() {
		act(() => {
			player.expanded = false;
			void goto(
				`/library?tab=albums&album=${encodeURIComponent(album.album)}&albumArtist=${encodeURIComponent(album.albumArtist)}`
			);
		});
	}

	function goArtist() {
		act(() => {
			player.expanded = false;
			void goto(`/library?tab=artists&artist=${encodeURIComponent(album.albumArtist)}`);
		});
	}

	function addToPlaylist() {
		act(() => void withTracks((tracks) => ui.openAddToPlaylist(tracks.map((track) => track.id))));
	}

	function organizeAlbum() {
		act(() => void withTracks((tracks) => ui.openOrganize(tracks.map((track) => track.id))));
	}

	function deleteAlbum() {
		act(() => void withTracks((tracks) => ui.openDeleteTracks(tracks)));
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
	aria-label={`Actions for ${album.album}`}
	tabindex="-1"
	style:left="{position.left}px"
	style:top="{position.top}px"
	style:visibility={measured ? 'visible' : 'hidden'}
	bind:this={menu}
	onkeydown={keydown}
>
	<span class="menutitle">{album.album} — {album.albumArtist}</span>
	<button type="button" role="menuitem" onclick={playAlbum}>
		<Play size={14} /> Play album
	</button>
	<button type="button" role="menuitem" onclick={shuffleAlbum}>
		<Shuffle size={14} /> Shuffle album
	</button>
	<button type="button" role="menuitem" onclick={queueAlbum}>
		<ListPlus size={14} /> Add album to queue
	</button>
	<div class="menuseparator"></div>
	<button type="button" role="menuitem" onclick={openAlbum}>
		<ExternalLink size={14} /> Open album
	</button>
	<button type="button" role="menuitem" onclick={goArtist}>
		<User size={14} /> Go to artist
	</button>
	<div class="menuseparator"></div>
	<button type="button" role="menuitem" onclick={addToPlaylist}>
		<ListMusic size={14} /> Add to playlist…
	</button>
	<button
		type="button"
		role="menuitem"
		onclick={organizeAlbum}
		disabled={!libraryStore.writable}
		title={libraryStore.writable ? 'Organize this album’s files' : 'Library storage is read-only'}
	>
		<FolderTree size={14} /> Organize files…
	</button>
	<div class="menuseparator"></div>
	<button
		class="danger"
		type="button"
		role="menuitem"
		onclick={deleteAlbum}
		disabled={!libraryStore.writable}
		title={libraryStore.writable
			? 'Delete this album’s files from storage'
			: 'Library storage is read-only'}
	>
		<Trash2 size={14} /> Delete album from library…
	</button>
</div>
