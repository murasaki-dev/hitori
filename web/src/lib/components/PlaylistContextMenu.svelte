<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/stores';
	import { ExternalLink, ListPlus, Pencil, Play, Trash2 } from 'lucide-svelte';
	import { api, type PlaylistSummary } from '$lib/stores/api';
	import { player } from '$lib/stores/player.svelte';
	import { toast } from '$lib/stores/toast.svelte';

	let {
		x,
		y,
		playlist,
		onclose,
		onchanged
	}: {
		x: number;
		y: number;
		playlist: PlaylistSummary;
		onclose: () => void;
		onchanged: () => void;
	} = $props();

	type Mode = 'menu' | 'rename' | 'delete';

	let mode = $state<Mode>('menu');
	let name = $state('');
	let busy = $state(false);
	let menu = $state<HTMLDivElement | null>(null);
	let width = $state(0);
	let height = $state(0);
	let viewportW = $state(typeof window !== 'undefined' ? window.innerWidth : 1280);
	let viewportH = $state(typeof window !== 'undefined' ? window.innerHeight : 800);
	let measured = $state(false);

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

	// A resized viewport or lost focus invalidates the anchor, so dismiss.
	function dismiss() {
		onclose();
	}

	function onScroll(event: Event) {
		const target = event.target as Node | null;
		if (menu && target && menu.contains(target)) return;
		dismiss();
	}

	function onClick(event: MouseEvent) {
		const target = event.target as Node | null;
		if (menu && target && menu.contains(target)) return;
		dismiss();
	}

	function onKeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			dismiss();
		}
	}

	onMount(() => {
		void measure();
		window.addEventListener('resize', dismiss);
		window.addEventListener('blur', dismiss);
		window.addEventListener('keydown', onKeydown);
		window.addEventListener('scroll', onScroll, true);
		window.addEventListener('click', onClick, true);
		requestAnimationFrame(() => menu?.querySelector<HTMLButtonElement>('button')?.focus());
		return () => {
			window.removeEventListener('resize', dismiss);
			window.removeEventListener('blur', dismiss);
			window.removeEventListener('keydown', onKeydown);
			window.removeEventListener('scroll', onScroll, true);
			window.removeEventListener('click', onClick, true);
		};
	});

	function keydown(event: KeyboardEvent) {
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		if ((event.target as HTMLElement | null)?.tagName === 'INPUT') return;
		event.preventDefault();
		const buttons = Array.from(menu?.querySelectorAll<HTMLButtonElement>('button') ?? []);
		if (!buttons.length) return;
		const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
		const next = (current + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length;
		buttons[next]?.focus();
	}

	function act(action: () => void) {
		action();
		onclose();
	}

	async function startRename() {
		name = playlist.name;
		mode = 'rename';
		await tick();
		await measure();
		const input = menu?.querySelector<HTMLInputElement>('input');
		input?.focus();
		input?.select();
	}

	async function backToMenu() {
		mode = 'menu';
		await tick();
		await measure();
		menu?.querySelector<HTMLButtonElement>('button')?.focus();
	}

	async function startDelete() {
		mode = 'delete';
		await tick();
		await measure();
		menu?.querySelector<HTMLButtonElement>('button')?.focus();
	}

	async function playPlaylist() {
		try {
			const detail = await api.playlist(playlist.id);
			const tracks = detail.tracks.map((entry) => entry.track);
			if (!tracks.length) {
				toast.error('This playlist is empty');
				return;
			}
			await player.playTracks(tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this playlist');
		}
	}

	async function addToQueue() {
		try {
			const detail = await api.playlist(playlist.id);
			const tracks = detail.tracks.map((entry) => entry.track);
			if (!tracks.length) {
				toast.error('This playlist is empty');
				return;
			}
			player.addToQueue(tracks);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not queue this playlist');
		}
	}

	async function saveRename(event: SubmitEvent) {
		event.preventDefault();
		const next = name.trim();
		if (!next || busy) return;
		busy = true;
		try {
			await api.updatePlaylist(playlist.id, { name: next });
			toast.success(`Renamed to “${next}”`);
			onchanged();
			onclose();
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not rename this playlist');
		} finally {
			busy = false;
		}
	}

	async function deletePlaylist() {
		if (busy) return;
		busy = true;
		try {
			await api.deletePlaylist(playlist.id);
			toast.success(`Deleted “${playlist.name}”`);
			onchanged();
			if ($page.url.pathname === `/playlists/${playlist.id}`) await goto('/playlists');
			onclose();
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not delete this playlist');
		} finally {
			busy = false;
		}
	}

	function openPlaylist() {
		act(() => void goto(`/playlists/${playlist.id}`));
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
	aria-label={`Actions for ${playlist.name}`}
	tabindex="-1"
	style:left="{position.left}px"
	style:top="{position.top}px"
	style:visibility={measured ? 'visible' : 'hidden'}
	bind:this={menu}
	onkeydown={keydown}
>
	{#if mode === 'menu'}
		<span class="menutitle">{playlist.name}</span>
		<button type="button" role="menuitem" onclick={() => act(() => void playPlaylist())}>
			<Play size={14} /> Play
		</button>
		<button type="button" role="menuitem" onclick={() => act(() => void addToQueue())}>
			<ListPlus size={14} /> Add to queue
		</button>
		<div class="menuseparator"></div>
		<button type="button" role="menuitem" onclick={() => void startRename()}>
			<Pencil size={14} /> Rename
		</button>
		<button type="button" role="menuitem" onclick={() => void startDelete()}>
			<Trash2 size={14} /> Delete
		</button>
		<div class="menuseparator"></div>
		<button type="button" role="menuitem" onclick={openPlaylist}>
			<ExternalLink size={14} /> Open
		</button>
	{:else if mode === 'rename'}
		<span class="menutitle">Rename playlist</span>
		<form class="menuform" onsubmit={saveRename}>
			<input
				class="menuinput"
				bind:value={name}
				maxlength="200"
				aria-label="Playlist name"
				autocomplete="off"
			/>
			<div class="menuformactions">
				<button type="button" role="menuitem" onclick={() => void backToMenu()}>Cancel</button>
				<button type="submit" role="menuitem" disabled={busy || !name.trim()}>
					{busy ? 'Saving…' : 'Save'}
				</button>
			</div>
		</form>
	{:else}
		<span class="menutitle">Delete this playlist?</span>
		<p class="menumessage">This removes the playlist, not the tracks in your library.</p>
		<div class="menuformactions">
			<button type="button" role="menuitem" onclick={() => void backToMenu()}>Cancel</button>
			<button
				class="danger"
				type="button"
				role="menuitem"
				disabled={busy}
				onclick={() => void deletePlaylist()}
			>
				{busy ? 'Deleting…' : 'Delete'}
			</button>
		</div>
	{/if}
</div>

<style>
	.menuform {
		margin: 0 3px;
	}

	.menuinput {
		width: 100%;
		padding: 7px 9px;
		font-size: 11px;
	}

	.menumessage {
		margin: 0 9px 8px;
		font-size: 10px;
		line-height: 1.4;
		color: var(--muted);
	}

	.menuformactions {
		display: flex;
		gap: 6px;
		margin-top: 6px;
	}

	.contextmenu .menuformactions button {
		width: auto;
		flex: 1;
		justify-content: center;
		border: 1px solid var(--line);
	}
</style>
