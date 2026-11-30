<script lang="ts">
	import { onMount } from 'svelte';
	import { Database, Disc3, Download, FileJson, HardDrive, ListMusic, Loader2, RefreshCw } from 'lucide-svelte';
	import { api } from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import {
		downloadBlob,
		downloadM3U,
		formatBytes,
		formatCount,
		formatDurationLong
	} from '$lib/format';

	let scanning = $state(false);
	let exportingTheme = $state(false);
	let exportingPlaylist = $state<number | null>(null);

	const status = $derived(libraryStore.status);
	const sourceLabel = $derived(status?.libraryMode === 'smb' ? 'SMB' : 'Local');

	onMount(() => {
		if (!libraryStore.status) void libraryStore.refresh();
		if (!libraryStore.playlists.length) void libraryStore.refreshPlaylists();
	});

	async function runScan() {
		if (scanning) return;
		scanning = true;
		try {
			await libraryStore.scan();
			toast.push('Library scan started');
			for (let i = 0; i < 120; i++) {
				await new Promise((resolve) => setTimeout(resolve, 1500));
				await libraryStore.refreshStatus();
				if (!libraryStore.status?.scanning) break;
			}
			await libraryStore.refresh();
			toast.success('Library scan finished');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not scan the library');
		} finally {
			scanning = false;
		}
	}

	async function exportTheme() {
		exportingTheme = true;
		try {
			const data = await api.exportAppearance();
			downloadBlob('hitori-appearance.json', JSON.stringify(data, null, 2), 'application/json');
			toast.success('Appearance JSON exported');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not export appearance');
		} finally {
			exportingTheme = false;
		}
	}

	async function exportPlaylist(id: number) {
		exportingPlaylist = id;
		try {
			const playlist = await api.playlist(id);
			downloadM3U(playlist);
			toast.success(`Exported “${playlist.name}”`);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not export this playlist');
		} finally {
			exportingPlaylist = null;
		}
	}
</script>

<div class="statgrid">
	<div class="statcard">
		<span class="statlabel"><Database size={12} /> Library size</span>
		<strong>{formatBytes(status?.totalSizeBytes ?? 0)}</strong>
	</div>
	<div class="statcard">
		<span class="statlabel"><HardDrive size={12} /> Tracks</span>
		<strong>{formatCount(status?.tracks ?? 0)}</strong>
	</div>
	<div class="statcard">
		<span class="statlabel"><Disc3 size={12} /> Albums</span>
		<strong>{formatCount(status?.albums ?? 0)}</strong>
	</div>
	<div class="statcard">
		<span class="statlabel"><ListMusic size={12} /> Playlists</span>
		<strong>{formatCount(status?.playlists ?? 0)}</strong>
	</div>
</div>

<div class="settingsgrid">
	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><HardDrive size={17} /></span>
			<div>
				<h2>Library storage</h2>
				<p>A read-only summary of what Hitori has indexed.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Library path</strong>
				<small><code>{status?.libraryPath || 'Not configured'}</code></small>
			</div>
			<div class="settingcontrol">
				<span class="badge accent">{sourceLabel}</span>
				<span class="badge {status?.libraryAvailable ? 'ok' : 'warn'}">
					{status?.libraryAvailable ? 'Available' : 'Unavailable'}
				</span>
			</div>
		</div>

		{#if status?.libraryError}
			<div class="notice slim" role="alert" style="margin-bottom:12px">
				<HardDrive size={14} />
				<span>{status.libraryError}</span>
			</div>
		{/if}

		<div class="settingrow">
			<div class="settingtext">
				<strong>Indexed collection</strong>
				<small>
					{formatCount(status?.tracks ?? 0)} tracks · {formatCount(status?.albums ?? 0)} albums ·
					{formatCount(status?.artists ?? 0)} artists
				</small>
			</div>
			<div class="settingcontrol">
				<span class="pill">{formatDurationLong(status?.totalDurationSecs ?? 0)}</span>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Scan</strong>
				<small>Re-read the library folder and reconcile changes. Audio files are never modified.</small>
			</div>
			<div class="settingcontrol">
				<button class="outlined" type="button" onclick={runScan} disabled={scanning}>
					{#if scanning}<Loader2 size={14} class="spin" />{:else}<RefreshCw size={14} />{/if}
					{scanning ? 'Scanning…' : 'Scan now'}
				</button>
			</div>
		</div>
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><FileJson size={17} /></span>
			<div>
				<h2>Export shortcuts</h2>
				<p>Download your appearance or take playlists to another player.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Appearance JSON</strong>
				<small>Theme seed, mode, glass values, layout, and identity settings.</small>
			</div>
			<div class="settingcontrol">
				<button class="outlined" type="button" onclick={exportTheme} disabled={exportingTheme}>
					<Download size={14} /> {exportingTheme ? 'Exporting…' : 'Export appearance'}
				</button>
			</div>
		</div>

		{#if libraryStore.playlists.length}
			{#each libraryStore.playlists as playlist (playlist.id)}
				<div class="settingrow">
					<div class="settingtext">
						<strong>{playlist.name}</strong>
						<small>{playlist.trackCount} tracks · {formatDurationLong(playlist.durationSecs)}</small>
					</div>
					<div class="settingcontrol">
						<button
							class="textbtn"
							type="button"
							onclick={() => exportPlaylist(playlist.id)}
							disabled={exportingPlaylist === playlist.id}
						>
							<Download size={13} />
							{exportingPlaylist === playlist.id ? 'Exporting…' : 'Export M3U'}
						</button>
					</div>
				</div>
			{/each}
		{:else}
			<p class="muted" style="font-size:11px;margin:6px 0 0">
				Create a playlist to see M3U export shortcuts here.
			</p>
		{/if}
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><Database size={17} /></span>
			<div>
				<h2>Data safety</h2>
				<p>Hitori keeps its database and artwork in the server data directory.</p>
			</div>
		</div>
		<p class="muted" style="font-size:11px;margin:2px 0 0;line-height:1.7">
			The database, artwork cache, and uploads live under the configured <code>HITORI_DATA</code>
			directory. Back up that folder to preserve playlists, statistics, artwork, and appearance
			settings. Library audio files are never moved or deleted by Hitori.
		</p>
	</section>
</div>
