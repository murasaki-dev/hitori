<script lang="ts">
	import AccountGate from '$lib/components/AccountGate.svelte';
	import { page } from '$app/stores';
	import '../app.css';
	import Sidebar from '$lib/components/Sidebar.svelte';
	import NowPlayingBar from '$lib/components/NowPlayingBar.svelte';
	import Toasts from '$lib/components/Toasts.svelte';
	import RecognizeModal from '$lib/components/RecognizeModal.svelte';
	import EditTrackModal from '$lib/components/EditTrackModal.svelte';
	import OrganizeModal from '$lib/components/OrganizeModal.svelte';
	import TrackContextMenu from '$lib/components/TrackContextMenu.svelte';
	import AlbumContextMenu from '$lib/components/AlbumContextMenu.svelte';
	import TrackInfoModal from '$lib/components/TrackInfoModal.svelte';
	import TrackTagsModal from '$lib/components/TrackTagsModal.svelte';
	import DeleteTracksModal from '$lib/components/DeleteTracksModal.svelte';
	import AddToPlaylistModal from '$lib/components/AddToPlaylistModal.svelte';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { downloadsStore } from '$lib/stores/downloads.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { ui } from '$lib/stores/ui.svelte';

	let { children: routeContent } = $props();

	const isGuestRoute = $derived(/^\/listen\/?$/.test($page.url.pathname));
	const isSettings = $derived($page.url.pathname.startsWith('/settings'));

	$effect(() => {
		void $page.url.pathname;
		requestAnimationFrame(() => {
			document.querySelector('.content')?.scrollTo({ top: 0 });
		});
		ui.closeDrawer();
	});

	function bootPrivate(_shell: HTMLElement) {
		void appearanceStore.boot();
		void settingsStore.load();
		void libraryStore.refresh();
		downloadsStore.ensureLoaded();
		player.boot();
		const cleanupKeyboard = player.attachKeyboard();

		const heartbeat = setInterval(() => void libraryStore.refreshStatus(), 30000);
		const scanPoll = setInterval(() => {
			if (libraryStore.scanning) void libraryStore.refreshStatus();
		}, 2500);
		const playlistsPoll = setInterval(() => void libraryStore.refreshPlaylists(), 60000);

		function destroy() {
			cleanupKeyboard();
			clearInterval(heartbeat);
			clearInterval(scanPoll);
			clearInterval(playlistsPoll);
			player.stopCastPolling();
			downloadsStore.stopPolling();
		}
		return { destroy };
	}
</script>

{#if isGuestRoute}
	{@render routeContent()}
{:else}
	<AccountGate>
		{#snippet children(signOut, signingOut, signOutError)}
			<div class="wallpaper-layer"></div>
			<div class="wallpaper-dim"></div>

			<div
				class="shell"
				use:bootPrivate
				class:sidebarcollapsed={appearanceStore.value.sidebarCollapsed}
				class:sidebarright={appearanceStore.value.sidebarSide === 'right'}
				class:mobiledraweropen={ui.drawerOpen}
			>
				<Sidebar />
				<main class="main" class:settingspage={isSettings}>
					<NowPlayingBar />
					<div class="account-actions">
						{#if signOutError}<span role="alert">{signOutError}</span>{/if}
						<button type="button" class="textbtn" disabled={signingOut} onclick={signOut}>
							{signingOut ? 'Signing out…' : 'Sign out'}
						</button>
					</div>
					<div class="content">
						{#key $page.url.pathname}
							<div class="page screen-enter">
								{@render routeContent()}
							</div>
						{/key}
					</div>
				</main>
			</div>

			{#if ui.drawerOpen}
				<button
					class="navigationbackdrop"
					type="button"
					aria-label="Close navigation"
					onclick={() => ui.closeDrawer()}
				></button>
			{/if}

			<Toasts />

			{#if ui.recognizeTrack}
				<RecognizeModal track={ui.recognizeTrack} onclose={() => ui.closeRecognize()} />
			{/if}
			{#if ui.editTrack}
				<EditTrackModal track={ui.editTrack} onclose={() => ui.closeEdit()} />
			{/if}
			{#if ui.organizeTracks && ui.organizeTracks.length}
				<OrganizeModal trackIds={ui.organizeTracks} onclose={() => ui.closeOrganize()} />
			{/if}

			<!-- Shared track overlays live at the root so `position: fixed` is measured
			     against the viewport, not the `.page.screen-enter` transform. -->
			{#if ui.trackMenu}
				{@const menu = ui.trackMenu}
				<TrackContextMenu
					x={menu.x}
					y={menu.y}
					track={menu.track}
					onclose={() => ui.closeTrackMenu()}
					oninfo={(track) => ui.openTrackInfo(track)}
					onaddplaylist={(track) => ui.openAddToPlaylist([track.id])}
					onchanged={() => {
						menu.onchanged?.();
						ui.notifyDataChanged();
					}}
				/>
			{/if}

			{#if ui.albumMenu}
				{@const menu = ui.albumMenu}
				<AlbumContextMenu
					x={menu.x}
					y={menu.y}
					album={menu.album}
					onclose={() => ui.closeAlbumMenu()}
				/>
			{/if}

			<TrackInfoModal track={ui.trackInfo} onclose={() => ui.closeTrackInfo()} />

			{#if ui.tagTarget}
				<TrackTagsModal target={ui.tagTarget} onclose={() => ui.closeTrackTags()} />
			{/if}

			{#if ui.deleteTracks}
				<DeleteTracksModal tracks={ui.deleteTracks} onclose={() => ui.closeDeleteTracks()} />
			{/if}

			<AddToPlaylistModal
				open={ui.addToPlaylistIds !== null}
				trackIds={ui.addToPlaylistIds ?? []}
				onclose={() => ui.closeAddToPlaylist()}
				ondone={() => ui.addToPlaylistDone?.()}
			/>
		{/snippet}
	</AccountGate>
{/if}

<style>
	.account-actions {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		flex-wrap: wrap;
		gap: 8px;
		padding-inline: 16px;
	}

	.account-actions span { color: var(--danger); }
	.account-actions button { min-height: 44px; }
</style>
