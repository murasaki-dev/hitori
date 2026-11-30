<script lang="ts">
	import { page } from '$app/stores';
	import {
		BarChart3,
		ChevronDown,
		ChevronsLeft,
		ChevronsRight,
		Compass,
		Database,
		LayoutDashboard,
		Library as LibraryIcon,
		ListMusic,
		Monitor,
		Palette,
		Plug,
		Radio as RadioIcon,
		Settings,
		SlidersHorizontal
	} from 'lucide-svelte';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { downloadsStore } from '$lib/stores/downloads.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { radioStore } from '$lib/stores/radio.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { type PlaylistSummary } from '$lib/stores/api';
	import { formatCount } from '$lib/format';
	import PlaylistContextMenu from '$lib/components/PlaylistContextMenu.svelte';

	let settingsOpen = $state(false);
	let playlistFilter = $state('');
	let resizing = $state(false);
	let playlistMenu = $state<{ x: number; y: number; playlist: PlaylistSummary } | null>(null);

	const pathname = $derived($page.url.pathname);
	const activeTab = $derived($page.url.searchParams.get('tab') ?? 'general');

	const collapsed = $derived(appearanceStore.value.sidebarCollapsed);
	const side = $derived(appearanceStore.value.sidebarSide);
	const appName = $derived(appearanceStore.value.siteName.trim() || 'Hitori');
	const logo = $derived(appearanceStore.value.logoUrl || '/logo.svg');

	const filteredPlaylists = $derived(
		libraryStore.playlists.filter((playlist) =>
			playlist.name.toLowerCase().includes(playlistFilter.trim().toLowerCase())
		)
	);

	const statusClass = $derived(
		!libraryStore.online
			? libraryStore.loading
				? 'warn'
				: 'danger'
			: libraryStore.scanning
				? 'warn'
				: 'ok'
	);
	const statusText = $derived(
		!libraryStore.online
			? libraryStore.loading
				? 'Connecting…'
				: 'Server offline'
			: libraryStore.scanning
				? 'Scanning library…'
				: `Online · ${formatCount(libraryStore.status?.tracks ?? 0)} tracks`
	);

	const settingsItems = [
		{ tab: 'general', label: 'General & Library', icon: SlidersHorizontal },
		{ tab: 'playback', label: 'Playback & Devices', icon: Monitor },
		{ tab: 'appearance', label: 'Appearance & Identity', icon: Palette },
		{ tab: 'data', label: 'Data', icon: Database }
	] as const;

	$effect(() => {
		if (pathname.startsWith('/settings')) settingsOpen = true;
	});

	function closeMobile() {
		ui.closeDrawer();
	}

	function toggleCollapsed() {
		appearanceStore.update({ sidebarCollapsed: !collapsed });
	}

	function openPlaylistMenu(event: MouseEvent, playlist: PlaylistSummary) {
		event.preventDefault();
		playlistMenu = { x: event.clientX, y: event.clientY, playlist };
	}

	function startResize(event: PointerEvent) {
		event.preventDefault();
		resizing = true;
		const startX = event.clientX;
		const startWidth = appearanceStore.value.sidebarWidth;
		const direction = side === 'right' ? -1 : 1;

		function move(moveEvent: PointerEvent) {
			const next = Math.min(340, Math.max(180, startWidth + direction * (moveEvent.clientX - startX)));
			appearanceStore.update({ sidebarWidth: Math.round(next) });
		}

		function up() {
			window.removeEventListener('pointermove', move);
			window.removeEventListener('pointerup', up);
			resizing = false;
			document.body.style.cursor = '';
			document.body.style.userSelect = '';
			void appearanceStore.flush();
		}

		document.body.style.cursor = 'col-resize';
		document.body.style.userSelect = 'none';
		window.addEventListener('pointermove', move);
		window.addEventListener('pointerup', up);
	}
</script>

<aside class:resizing class:settingsexpanded={settingsOpen} aria-label="Primary navigation">
	<button
		class="sidebarresize"
		type="button"
		aria-label="Resize sidebar"
		title="Drag to resize"
		onpointerdown={startResize}
	></button>

	<a class="brand" href="/" onclick={closeMobile} title={appName}>
		<img src={logo} alt="" />
		<span class="brandtext">
			<strong>{appName}</strong>
			<small>{appearanceStore.value.tagline || 'Self-hosted music'}</small>
		</span>
	</a>

	<button
		class="iconbtn sidebarcollapse"
		type="button"
		onclick={toggleCollapsed}
		aria-label={collapsed ? 'Expand sidebar' : 'Collapse sidebar'}
		title={collapsed ? 'Expand sidebar' : 'Collapse sidebar'}
	>
		{#if collapsed}
			{#if side === 'right'}<ChevronsLeft size={16} />{:else}<ChevronsRight size={16} />{/if}
		{:else}
			{#if side === 'right'}<ChevronsRight size={16} />{:else}<ChevronsLeft size={16} />{/if}
		{/if}
	</button>

	<nav class="nav" aria-label="Main">
		<a
			class="navlink"
			class:active={pathname === '/'}
			href="/"
			onclick={closeMobile}
			title="Overview"
		>
			<LayoutDashboard size={17} />
			<span class="navlabel">Overview</span>
		</a>
		<a
			class="navlink"
			class:active={pathname.startsWith('/library')}
			href="/library"
			onclick={closeMobile}
			title="Library"
		>
			<LibraryIcon size={17} />
			<span class="navlabel">Library</span>
			<span class="count">{formatCount(libraryStore.status?.tracks ?? 0)}</span>
		</a>
		<a
			class="navlink"
			class:active={pathname.startsWith('/playlists')}
			href="/playlists"
			onclick={closeMobile}
			title="Playlists"
		>
			<ListMusic size={17} />
			<span class="navlabel">Playlists</span>
			<span class="count">{formatCount(libraryStore.playlists.length)}</span>
		</a>
		<a
			class="navlink discoverlink"
			class:active={pathname.startsWith('/discover')}
			href="/discover"
			onclick={closeMobile}
			title={`Discover${downloadsStore.activeCount > 0 ? ` (${downloadsStore.activeCount} downloading)` : ''}`}
		>
			<span class="navicon">
				<Compass size={17} />
				{#if downloadsStore.activeCount > 0}<span class="downloadcorner" aria-hidden="true"></span>{/if}
			</span>
			<span class="navlabel">Discover</span>
			{#if downloadsStore.activeCount > 0}
				<span class="count active-downloads" title={`${downloadsStore.activeCount} active download${downloadsStore.activeCount === 1 ? '' : 's'}`}>
					<span class="downloaddot" aria-hidden="true"></span>{downloadsStore.activeCount}
				</span>
			{/if}
		</a>
		<a
			class="navlink radiolink"
			class:active={pathname.startsWith('/radio')}
			href="/radio"
			onclick={closeMobile}
			title="Radio"
		>
			<span class="navicon">
				<RadioIcon size={17} />
				{#if radioStore.playing}<span class="radiolivedot" aria-hidden="true"></span>{/if}
			</span>
			<span class="navlabel">Radio</span>
			{#if radioStore.playing}
				<span class="count onairbadge" title="On air">
					<span class="downloaddot" aria-hidden="true"></span>On air
				</span>
			{/if}
		</a>
		<a
			class="navlink"
			class:active={pathname.startsWith('/stats')}
			href="/stats"
			onclick={closeMobile}
			title="Stats"
		>
			<BarChart3 size={17} />
			<span class="navlabel">Stats</span>
		</a>
		<a
			class="navlink"
			class:active={pathname.startsWith('/providers')}
			href="/providers"
			onclick={closeMobile}
			title="Providers"
		>
			<Plug size={17} />
			<span class="navlabel">Providers</span>
		</a>

		<button
			class="navlink settingsnavtoggle"
			class:active={pathname.startsWith('/settings')}
			type="button"
			aria-expanded={settingsOpen}
			aria-controls="settings-submenu"
			onclick={() => (settingsOpen = !settingsOpen)}
			title="Settings"
		>
			<Settings size={17} />
			<span class="navlabel">Settings</span>
			<ChevronDown class={settingsOpen ? 'settingschevron expanded' : 'settingschevron'} size={14} />
		</button>

		{#if settingsOpen}
			<div class="settingssubmenu" id="settings-submenu">
				{#each settingsItems as item (item.tab)}
					<a
						href={`/settings?tab=${item.tab}`}
						class:active={pathname.startsWith('/settings') && activeTab === item.tab}
						onclick={closeMobile}
						title={item.label}
					>
						<item.icon size={13} />
						<span class="submenutext">{item.label}</span>
					</a>
				{/each}
			</div>
		{/if}
	</nav>

	<div class="sideheading">
		<span>Quick playlists</span>
		<span>{formatCount(libraryStore.playlists.length)}</span>
	</div>
	<input
		class="side-search"
		type="search"
		placeholder="Filter playlists…"
		bind:value={playlistFilter}
		aria-label="Filter quick playlists"
	/>
	<div class="side-scroll">
		{#each filteredPlaylists as playlist (playlist.id)}
			<a
				class="playlistlink"
				class:active={pathname === `/playlists/${playlist.id}`}
				href={`/playlists/${playlist.id}`}
				onclick={closeMobile}
				oncontextmenu={(event) => openPlaylistMenu(event, playlist)}
				title={`${playlist.name} · ${playlist.trackCount} tracks`}
			>
				<img
					src={playlist.coverUrl || playlist.previewArtworks[0] || '/default-cover.svg'}
					alt=""
					loading="lazy"
				/>
				<span class="playlistmeta">
					<strong>{playlist.name}</strong>
					<small>{playlist.trackCount} tracks</small>
				</span>
			</a>
		{:else}
			<p class="muted" style="font-size:10px;padding:4px 9px;margin:0">
				{playlistFilter ? 'No matching playlists' : 'No playlists yet'}
			</p>
		{/each}
	</div>

	<div class="server" title={`${statusText}${libraryStore.health ? ` · v${libraryStore.health.version}` : ''}`}>
		<span class="statusdot {statusClass}"></span>
		<span class="servertext">
			{statusText}{#if libraryStore.health}<span class="muted"> · v{libraryStore.health.version}</span>{/if}
		</span>
	</div>

	{#if playlistMenu}
		<PlaylistContextMenu
			x={playlistMenu.x}
			y={playlistMenu.y}
			playlist={playlistMenu.playlist}
			onclose={() => (playlistMenu = null)}
			onchanged={() => void libraryStore.refreshPlaylists()}
		/>
	{/if}
</aside>

<style>
	.radiolivedot {
		position: absolute;
		top: -3px;
		right: -4px;
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: var(--ok);
		box-shadow: 0 0 0 2px var(--surface-low);
		animation: radiolive 1.8s ease-in-out infinite;
	}

	.navlink .onairbadge {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		color: var(--ok);
		background: color-mix(in srgb, var(--ok) 18%, transparent);
	}

	@keyframes radiolive {
		0%,
		100% {
			opacity: 0.55;
			transform: scale(0.9);
		}

		50% {
			opacity: 1;
			transform: scale(1);
		}
	}
</style>
