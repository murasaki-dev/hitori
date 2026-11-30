<script lang="ts">
	import { onMount } from 'svelte';
	import {
		ChevronRight,
		ChevronUp,
		Cookie,
		Copy,
		Download,
		Eye,
		EyeOff,
		FolderOpen,
		FolderTree,
		HardDrive,
		KeyRound,
		Loader2,
		Network,
		PlugZap,
		RefreshCw,
		Sparkles,
		Trash2,
		TriangleAlert,
		Wand2
	} from 'lucide-svelte';
	import {
		api,
		type DownloadFormat,
		type LibrarySource,
		type LibrarySourceUpdate,
		type Settings,
		type SmbBrowseResult,
		type SmbShareItem,
		type SmbTestResult,
		type SpotifyCookieStatus,
		type YouTubeCookieStatus
	} from '$lib/stores/api';
	import Modal from '$lib/components/Modal.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatBytes, formatCount, formatDateTime, timeAgo } from '$lib/format';
	import { ORGANIZE_TOKENS, sampleTemplatePreview } from '$lib/organize';

	let scanning = $state(false);
	let enriching = $state(false);
	let template = $state(settingsStore.value.organizeTemplate);
	let templateInput = $state<HTMLInputElement | null>(null);
	let templateTouched = $state(false);
	let downloadFormat = $state<DownloadFormat>(settingsStore.value.downloadFormat);
	let spotifyClientId = $state('');
	let spotifyClientSecret = $state('');
	let revealSecret = $state(false);
	let savingSpotify = $state(false);
	let downloadsDraftSynced = false;
	let cookieText = $state('');
	let cookieStatus = $state<YouTubeCookieStatus | null>(null);
	let cookieStatusLoading = $state(true);
	let savingCookies = $state(false);
	let removingCookies = $state(false);
	let spotifyCookieText = $state('');
	let spotifyCookieStatus = $state<SpotifyCookieStatus | null>(null);
	let spotifyCookieStatusLoading = $state(true);
	let savingSpotifyCookies = $state(false);
	let removingSpotifyCookies = $state(false);

	let source = $state<LibrarySource | null>(null);
	let sourceLoading = $state(true);
	let sourceMode = $state<'local' | 'smb'>('local');
	let sourceBusy = $state<'save' | 'local' | 'test' | 'shares' | null>(null);

	let smbHost = $state('');
	let smbPort = $state(445);
	let smbShare = $state('');
	let smbPath = $state('');
	let smbUsername = $state('');
	let smbPassword = $state('');
	let smbDomain = $state('');
	let smbGuest = $state(false);
	let smbPoll = $state(300);
	let smbHasPassword = $state(false);
	let smbClearPassword = $state(false);
	let revealSmbPassword = $state(false);
	let smbTest = $state<SmbTestResult | null>(null);
	let smbShares = $state<SmbShareItem[]>([]);
	let smbNoticeError = $state('');

	let browseOpen = $state(false);
	let browseLoading = $state(false);
	let browseError = $state('');
	let browseDir = $state<SmbDirectory | null>(null);

	type SmbDirectory = Extract<SmbBrowseResult, { kind: 'directory' }>;

	const smbPollOptions = [
		{ value: 0, label: 'Manual only (0)' },
		{ value: 120, label: 'Every 2 minutes (120)' },
		{ value: 300, label: 'Every 5 minutes (300)' },
		{ value: 900, label: 'Every 15 minutes (900)' },
		{ value: 3600, label: 'Every hour (3600)' }
	];

	const downloadFormats: DownloadFormat[] = ['mp3', 'flac', 'opus', 'm4a', 'ogg', 'wav'];

	const status = $derived(libraryStore.status);
	const writable = $derived(status?.libraryWritable ?? false);
	const activeMode = $derived(source?.mode ?? status?.libraryMode ?? 'local');
	const readOnlyLabel = $derived(activeMode === 'smb' ? 'Read-only' : 'Read-only (:ro)');
	const readOnlyTag = $derived(activeMode === 'smb' ? 'Read-only' : '(:ro)');
	const readOnlyHint = $derived(activeMode === 'smb' ? 'Library is read-only' : 'Library is mounted read-only');
	const activePath = $derived(source?.displayPath || status?.libraryPath || 'Not configured');
	const templatePreview = $derived(sampleTemplatePreview(template));
	const hasSpotifySecret = $derived(settingsStore.value.hasSpotifyClientSecret);
	const smbTestSummary = $derived.by(() => {
		const result = smbTest;
		if (!result?.ok) return '';
		const folders = `${formatCount(result.folderCount)} folder${result.folderCount === 1 ? '' : 's'}`;
		const audio = `${formatCount(result.audioCount)} audio file${result.audioCount === 1 ? '' : 's'}`;
		return `Connected · ${result.writable ? 'Writable' : 'Read-only'} · ${folders} · ${audio}`;
	});
	const browseCrumbs = $derived.by(() => {
		if (!browseDir) return [] as { name: string; path: string }[];
		const parts = browseDir.path.split('/').filter(Boolean);
		return parts.map((name, index) => ({ name, path: parts.slice(0, index + 1).join('/') }));
	});
	const cookieStatusLabel = $derived(
		cookieStatusLoading
			? 'Checking…'
			: cookieStatus?.present
				? `Saved · ${timeAgo(cookieStatus.updatedAt)}${cookieStatus.bytes !== null ? ` · ${formatBytes(cookieStatus.bytes)}` : ''}`
				: 'Not set'
	);
	const spotifyCookieStatusLabel = $derived(
		spotifyCookieStatusLoading
			? 'Checking…'
			: spotifyCookieStatus?.present
				? spotifyCookieStatus.hasAuthCookie
					? `Signed in · ${spotifyCookieStatus.cookieCount} cookie${spotifyCookieStatus.cookieCount === 1 ? '' : 's'}`
					: `Saved · ${spotifyCookieStatus.cookieCount} cookie${spotifyCookieStatus.cookieCount === 1 ? '' : 's'} (missing sp_dc)`
				: 'Not synced'
	);
	const spotifyCookieBadge = $derived(
		spotifyCookieStatus?.present && spotifyCookieStatus.hasAuthCookie ? 'ok' : 'warn'
	);

	onMount(() => {
		if (!libraryStore.status) void libraryStore.refresh();
		if (!settingsStore.loaded) void settingsStore.load();
		void loadSource();
		void loadCookieStatus();
		void loadSpotifyCookieStatus();
	});

	async function loadSource() {
		sourceLoading = true;
		try {
			source = await api.librarySource();
			applySource(source);
		} catch {
			// Older builds may not expose the source endpoint yet; fall back to
			// the local summary already provided by the library status.
			source = null;
		} finally {
			sourceLoading = false;
		}
	}

	function applySource(next: LibrarySource) {
		sourceMode = next.mode;
		smbHost = next.smb.host;
		smbPort = next.smb.port || 445;
		smbShare = next.smb.share;
		smbPath = next.smb.path;
		smbUsername = next.smb.username;
		smbDomain = next.smb.domain;
		smbGuest = next.smb.guest;
		smbPoll = next.smb.pollIntervalSecs;
		smbHasPassword = next.smb.hasPassword;
		smbPassword = '';
		smbClearPassword = false;
		smbTest = null;
		smbNoticeError = '';
	}

	function smbTarget() {
		return {
			host: smbHost.trim(),
			port: Number(smbPort) || 445,
			...(smbGuest
				? { guest: true }
				: {
						guest: false,
						username: smbUsername.trim(),
						domain: smbDomain.trim() || undefined,
						...(smbPassword ? { password: smbPassword } : {})
					})
		};
	}

	function errorText(error: unknown, fallback: string) {
		return error instanceof Error ? error.message : fallback;
	}

	async function listShares() {
		if (!smbHost.trim()) {
			smbNoticeError = 'Enter the host or IP address first.';
			return;
		}
		sourceBusy = 'shares';
		smbNoticeError = '';
		try {
			const result = await api.browseSmb({ ...smbTarget(), share: '' });
			if (result.kind === 'shares') {
				smbShares = result.shares;
				if (!smbShares.length) smbNoticeError = 'This server did not return any shares.';
			}
		} catch (error) {
			smbShares = [];
			smbNoticeError = errorText(error, 'Could not list shares');
		} finally {
			sourceBusy = null;
		}
	}

	async function testSmbConnection() {
		if (!smbHost.trim()) {
			smbNoticeError = 'Enter the host or IP address first.';
			return;
		}
		sourceBusy = 'test';
		smbNoticeError = '';
		smbTest = null;
		try {
			const result = await api.testSmb({
				...smbTarget(),
				share: smbShare.trim() || undefined,
				path: smbPath.trim() || undefined
			});
			smbTest = result;
			if (result.shares.length) smbShares = result.shares;
			if (result.error) smbNoticeError = result.error;
		} catch (error) {
			smbNoticeError = errorText(error, 'Could not test the SMB connection');
		} finally {
			sourceBusy = null;
		}
	}

	async function saveSmbAndScan() {
		if (!smbHost.trim() || !smbShare.trim()) {
			smbNoticeError = 'Host and share name are required.';
			return;
		}
		sourceBusy = 'save';
		smbNoticeError = '';
		try {
			const payload: LibrarySourceUpdate = {
				mode: 'smb',
				autoScan: true,
				smb: {
					host: smbHost.trim(),
					port: Number(smbPort) || 445,
					share: smbShare.trim(),
					path: smbPath.trim(),
					guest: smbGuest,
					pollIntervalSecs: Number(smbPoll) || 0,
					...(smbGuest
						? {}
						: {
								username: smbUsername.trim(),
								domain: smbDomain.trim() || undefined
							}),
					...(smbPassword ? { password: smbPassword } : {}),
					...(smbClearPassword && !smbPassword ? { clearPassword: true } : {})
				}
			};
			source = await api.saveLibrarySource(payload);
			// Some builds return only a status flag; re-read the canonical view then.
			if (!source?.smb) source = await api.librarySource();
			applySource(source);
			sourceMode = 'smb';
			await libraryStore.refresh();
			void libraryStore.refreshStatus();
			toast.success('SMB library saved — scan started');
		} catch (error) {
			smbNoticeError = errorText(error, 'Could not save the SMB library');
			toast.error(smbNoticeError);
		} finally {
			sourceBusy = null;
		}
	}

	async function switchToLocal() {
		sourceBusy = 'local';
		smbNoticeError = '';
		try {
			source = await api.saveLibrarySource({ mode: 'local', autoScan: true });
			if (!source?.smb) source = await api.librarySource();
			applySource(source);
			await libraryStore.refresh();
			void libraryStore.refreshStatus();
			toast.success('Switched to the local folder — scan started');
		} catch (error) {
			toast.error(errorText(error, 'Could not switch to the local folder'));
		} finally {
			sourceBusy = null;
		}
	}

	async function openBrowser() {
		if (!smbHost.trim() || !smbShare.trim()) {
			smbNoticeError = 'Enter a host and share name before browsing.';
			return;
		}
		browseOpen = true;
		browseDir = null;
		browseError = '';
		await loadBrowseDir(smbPath.trim());
	}

	async function loadBrowseDir(path: string) {
		browseLoading = true;
		browseError = '';
		try {
			const result = await api.browseSmb({ ...smbTarget(), share: smbShare.trim(), path });
			if (result.kind !== 'directory') {
				browseDir = null;
				browseError = 'This share did not return a folder listing.';
			} else {
				browseDir = result;
			}
		} catch (error) {
			browseDir = null;
			browseError = errorText(error, 'Could not browse this folder');
		} finally {
			browseLoading = false;
		}
	}

	function goUp() {
		if (!browseDir || browseDir.parentPath === null) return;
		void loadBrowseDir(browseDir.parentPath);
	}

	function selectBrowsedFolder() {
		if (!browseDir) return;
		smbPath = browseDir.path;
		browseOpen = false;
	}

	$effect(() => {
		if (settingsStore.loaded && !templateTouched) {
			template = settingsStore.value.organizeTemplate;
		}
	});

	$effect(() => {
		if (settingsStore.loaded && !downloadsDraftSynced) {
			downloadFormat = settingsStore.value.downloadFormat;
			spotifyClientId = settingsStore.value.spotifyClientId;
			downloadsDraftSynced = true;
		}
	});

	type BooleanSetting =
		| 'autoFetchArtwork'
		| 'autoFetchLyrics'
		| 'autoRecognize'
		| 'writeTagsToFiles'
		| 'pruneEmptyDirs'
		| 'autoMatchDownloads'
		| 'organizeDownloads';

	async function toggleSetting(key: BooleanSetting) {
		try {
			await settingsStore.save({ [key]: !settingsStore.value[key] });
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save the setting');
		}
	}

	async function saveDownloadFormat(event: Event) {
		const select = event.currentTarget as HTMLSelectElement;
		const value = select.value as DownloadFormat;
		try {
			await settingsStore.save({ downloadFormat: value });
			downloadFormat = settingsStore.value.downloadFormat;
			toast.success('Preferred download format saved');
		} catch (error) {
			select.value = settingsStore.value.downloadFormat;
			downloadFormat = settingsStore.value.downloadFormat;
			toast.error(error instanceof Error ? error.message : 'Could not save the download format');
		}
	}

	async function saveSpotifyCredentials() {
		savingSpotify = true;
		try {
			const patch: Partial<Settings> = { spotifyClientId: spotifyClientId.trim() };
			if (spotifyClientSecret.trim()) patch.spotifyClientSecret = spotifyClientSecret.trim();
			await settingsStore.save(patch);
			spotifyClientId = settingsStore.value.spotifyClientId;
			spotifyClientSecret = '';
			toast.success('Spotify credentials saved');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save Spotify credentials');
		} finally {
			savingSpotify = false;
		}
	}

	async function loadCookieStatus() {
		try {
			cookieStatus = await api.youtubeCookies();
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not load YouTube cookie status');
		} finally {
			cookieStatusLoading = false;
		}
	}

	async function readCookieFile(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		if (!file) return;
		try {
			cookieText = await file.text();
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not read the selected cookies file');
		} finally {
			input.value = '';
		}
	}

	async function saveCookies() {
		const content = cookieText.trim();
		if (!content || savingCookies) return;
		const pairingToken = cookieStatus?.pairingToken;
		if (!pairingToken) {
			toast.error('Pairing token unavailable — reload the settings page and try again');
			return;
		}
		savingCookies = true;
		try {
			await api.saveYouTubeCookies(content, pairingToken);
			cookieText = '';
			await loadCookieStatus();
			toast.success('YouTube cookies saved');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save YouTube cookies');
		} finally {
			savingCookies = false;
		}
	}

	async function removeCookies() {
		if (removingCookies) return;
		const pairingToken = cookieStatus?.pairingToken;
		if (!pairingToken) {
			toast.error('Pairing token unavailable — reload the settings page and try again');
			return;
		}
		removingCookies = true;
		try {
			cookieStatus = await api.removeYouTubeCookies(pairingToken);
			cookieStatusLoading = false;
			toast.success('YouTube cookies removed');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not remove YouTube cookies');
		} finally {
			removingCookies = false;
		}
	}

	async function copyPairingToken() {
		const pairingToken = cookieStatus?.pairingToken;
		if (!pairingToken) return;
		try {
			await navigator.clipboard.writeText(pairingToken);
			toast.success('Pairing token copied');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not copy the pairing token');
		}
	}

	async function loadSpotifyCookieStatus() {
		try {
			spotifyCookieStatus = await api.spotifyCookies();
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not load Spotify cookie status');
		} finally {
			spotifyCookieStatusLoading = false;
		}
	}

	async function readSpotifyCookieFile(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		if (!file) return;
		try {
			spotifyCookieText = await file.text();
		} catch (error) {
			toast.error(
				error instanceof Error ? error.message : 'Could not read the selected Spotify cookies file'
			);
		} finally {
			input.value = '';
		}
	}

	async function saveSpotifyCookies() {
		const content = spotifyCookieText.trim();
		if (!content || savingSpotifyCookies) return;
		const pairingToken = spotifyCookieStatus?.pairingToken || cookieStatus?.pairingToken;
		if (!pairingToken) {
			toast.error('Pairing token unavailable — reload the settings page and try again');
			return;
		}
		savingSpotifyCookies = true;
		try {
			spotifyCookieStatus = await api.saveSpotifyCookies(content, pairingToken);
			spotifyCookieText = '';
			spotifyCookieStatusLoading = false;
			toast.success('Spotify cookies saved');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save Spotify cookies');
		} finally {
			savingSpotifyCookies = false;
		}
	}

	async function removeSpotifyCookies() {
		if (removingSpotifyCookies) return;
		const pairingToken = spotifyCookieStatus?.pairingToken || cookieStatus?.pairingToken;
		if (!pairingToken) {
			toast.error('Pairing token unavailable — reload the settings page and try again');
			return;
		}
		removingSpotifyCookies = true;
		try {
			spotifyCookieStatus = await api.removeSpotifyCookies(pairingToken);
			spotifyCookieStatusLoading = false;
			toast.success('Spotify cookies removed');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not remove Spotify cookies');
		} finally {
			removingSpotifyCookies = false;
		}
	}

	async function saveTemplate() {
		const value = template.trim();
		if (!value) {
			template = settingsStore.value.organizeTemplate;
			return;
		}
		if (value === settingsStore.value.organizeTemplate) return;
		try {
			await settingsStore.save({ organizeTemplate: value });
			template = settingsStore.value.organizeTemplate;
			toast.success('Organize template saved');
		} catch (error) {
			template = settingsStore.value.organizeTemplate;
			toast.error(error instanceof Error ? error.message : 'Could not save the template');
		} finally {
			templateTouched = false;
		}
	}

	function insertToken(token: string) {
		const input = templateInput;
		const start = input?.selectionStart ?? template.length;
		const end = input?.selectionEnd ?? template.length;
		template = `${template.slice(0, start)}${token}${template.slice(end)}`;
		templateTouched = true;
		requestAnimationFrame(() => {
			input?.focus();
			input?.setSelectionRange(start + token.length, start + token.length);
		});
	}

	async function saveThreshold(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const value = Math.min(300, Math.max(5, Math.round(Number(input.value) || 30)));
		input.value = String(value);
		try {
			await settingsStore.save({ scrobbleThresholdSecs: value });
			toast.success('Scrobble threshold saved');
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not save the threshold');
		}
	}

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
			const report = libraryStore.status?.lastScan;
			toast.success(
				report
					? `Scan finished · ${report.added} added, ${report.updated} updated, ${report.removed} removed`
					: 'Library scan finished'
			);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not scan the library');
		} finally {
			scanning = false;
		}
	}

	async function enrichMetadata() {
		enriching = true;
		try {
			await api.enrichMetadata();
			toast.success('Metadata enrichment started in the background');
			setTimeout(() => void libraryStore.refreshStatus(), 2500);
		} catch (error) {
			toast.error(error instanceof Error ? error.message : 'Could not start metadata enrichment');
		} finally {
			enriching = false;
		}
	}
</script>

<div class="settingsgrid">
	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><HardDrive size={17} /></span>
			<div>
				<h2>Library</h2>
				<p>Choose a local folder or an SMB network share, then scan its audio files.</p>
			</div>
		</div>

		{#if sourceLoading}
			<div class="loadingline"><Loader2 size={14} class="spin" /> Loading library source…</div>
		{:else}
			<div class="sourceswitch" role="tablist" aria-label="Library source">
				<button
					class="sourcetab"
					class:active={sourceMode === 'local'}
					type="button"
					role="tab"
					aria-selected={sourceMode === 'local'}
					onclick={() => (sourceMode = 'local')}
				>
					<HardDrive size={14} /> Local folder
				</button>
				<button
					class="sourcetab"
					class:active={sourceMode === 'smb'}
					type="button"
					role="tab"
					aria-selected={sourceMode === 'smb'}
					onclick={() => (sourceMode = 'smb')}
				>
					<Network size={14} /> SMB network share
				</button>
			</div>

			{#if status?.libraryError}
				<div class="notice slim smbstatus" role="alert">
					<TriangleAlert size={14} />
					<span>{status.libraryError}</span>
				</div>
			{/if}

			{#if sourceMode === 'local'}
				<div class="sourcepanel">
					<div class="sourcepath">
						<span class="sourcecaption">Local folder</span>
						<code>{source?.localPath || status?.libraryPath || 'Not configured'}</code>
					</div>
					<div class="sourcemeta">
						<span class="badge {(source?.available ?? status?.libraryAvailable) ? 'ok' : 'warn'}">
							{(source?.available ?? status?.libraryAvailable) ? 'Available' : 'Unavailable'}
						</span>
						<span class="badge {(source?.writable ?? status?.libraryWritable) ? 'ok' : 'warn'}">
							{(source?.writable ?? status?.libraryWritable) ? 'Writable' : 'Read-only'}
						</span>
						{#if source?.envConfigured}
							<span class="badge accent">HITORI_LIBRARY</span>
						{/if}
					</div>
					<div class="sourceactions">
						{#if source?.mode === 'smb'}
							<button class="filled" type="button" onclick={switchToLocal} disabled={sourceBusy !== null}>
								{#if sourceBusy === 'local'}<Loader2 size={14} class="spin" />{:else}<HardDrive size={14} />{/if}
								{sourceBusy === 'local' ? 'Switching…' : 'Switch to local folder'}
							</button>
						{/if}
						<button class="outlined" type="button" onclick={runScan} disabled={scanning}>
							{#if scanning}<Loader2 size={14} class="spin" />{:else}<RefreshCw size={14} />{/if}
							{scanning ? 'Scanning…' : 'Scan library now'}
						</button>
					</div>
				</div>
			{:else}
				<div class="sourcepanel smbform">
					{#if source?.mode === 'smb'}
						<div class="sourceactive">
							<Network size={13} />
							<code>{source.displayPath}</code>
							<span class="badge {source.available ? 'ok' : 'warn'}">
								{source.available ? 'Available' : 'Unavailable'}
							</span>
							<span class="badge {source.writable ? 'ok' : 'warn'}">
								{source.writable ? 'Writable' : 'Read-only'}
							</span>
						</div>
					{/if}

					<div class="smbgrid hostport">
						<label>
							Host / IP
							<input
								bind:value={smbHost}
								placeholder="192.168.0.50 or nas.local"
								autocomplete="off"
								spellcheck="false"
							/>
						</label>
						<label>
							Port
							<input type="number" min="1" max="65535" bind:value={smbPort} />
						</label>
					</div>

					<div class="smbtoggle">
						<div class="settingtext">
							<strong>Guest / anonymous access</strong>
							<small>Connect without a username or password.</small>
						</div>
						<button
							class="switch"
							class:on={smbGuest}
							type="button"
							onclick={() => (smbGuest = !smbGuest)}
							aria-pressed={smbGuest}
							aria-label="Guest / anonymous access"
						></button>
					</div>

					{#if !smbGuest}
						<div class="smbgrid">
							<label>
								Username
								<input bind:value={smbUsername} placeholder="Optional" autocomplete="username" />
							</label>
							<label>
								Domain / Workgroup
								<input bind:value={smbDomain} placeholder="Optional" autocomplete="off" />
							</label>
							<label class="span2">
								Password
								<span class="secretinput">
									<input
										bind:value={smbPassword}
										type={revealSmbPassword ? 'text' : 'password'}
										placeholder={smbHasPassword
											? 'Saved — enter a new password to replace'
											: 'Optional'}
										autocomplete="new-password"
										oninput={() => (smbClearPassword = false)}
									/>
									<button
										class="iconbtn"
										type="button"
										onclick={() => (revealSmbPassword = !revealSmbPassword)}
										aria-label={revealSmbPassword ? 'Hide password' : 'Reveal password'}
										title={revealSmbPassword ? 'Hide password' : 'Reveal password'}
									>
										{#if revealSmbPassword}<EyeOff size={14} />{:else}<Eye size={14} />{/if}
									</button>
								</span>
							</label>
						</div>
						{#if smbHasPassword || smbClearPassword}
							<div class="smbpassnote">
								{#if smbClearPassword}
									<span class="badge warn">Will clear on save</span>
								{:else}
									<span class="badge ok">Saved</span>
								{/if}
								{#if smbHasPassword && !smbClearPassword}
									<button
										class="textbtn danger"
										type="button"
										onclick={() => {
											smbClearPassword = true;
											smbPassword = '';
										}}
									>
										Clear
									</button>
								{:else if smbClearPassword}
									<button
										class="textbtn"
										type="button"
										onclick={() => (smbClearPassword = false)}
									>
										Keep saved password
									</button>
								{/if}
							</div>
						{/if}
					{/if}

					<label>
						Share name
						<span class="inputwithaction">
							<input
								bind:value={smbShare}
								placeholder="e.g. Media"
								autocomplete="off"
								spellcheck="false"
							/>
							<button class="tonal" type="button" onclick={listShares} disabled={sourceBusy !== null}>
								{#if sourceBusy === 'shares'}<Loader2 size={13} class="spin" />{/if}
								List shares
							</button>
						</span>
					</label>

					{#if smbShares.length}
						<div class="sharechips" role="group" aria-label="Available shares">
							{#each smbShares as share (share.name)}
								<button
									class="chip"
									class:active={smbShare === share.name}
									type="button"
									onclick={() => (smbShare = share.name)}
									title={share.comment || share.name}
								>
									{share.name}
								</button>
							{/each}
						</div>
					{/if}

					<div class="smbgrid">
						<label>
							Directory inside share
							<span class="inputwithaction">
								<input
									bind:value={smbPath}
									placeholder="Optional subpath, e.g. Music/FLAC"
									autocomplete="off"
									spellcheck="false"
								/>
								<button class="tonal" type="button" onclick={openBrowser} disabled={sourceBusy !== null}>
									<FolderOpen size={13} /> Browse…
								</button>
							</span>
						</label>
						<label>
							Auto-rescan interval
							<select bind:value={smbPoll}>
								{#each smbPollOptions as option (option.value)}
									<option value={option.value}>{option.label}</option>
								{/each}
							</select>
						</label>
					</div>

					<div class="sourceactions">
						<button
							class="outlined"
							type="button"
							onclick={testSmbConnection}
							disabled={sourceBusy !== null}
						>
							{#if sourceBusy === 'test'}<Loader2 size={14} class="spin" />{:else}<PlugZap size={14} />{/if}
							{sourceBusy === 'test' ? 'Testing…' : 'Test connection'}
						</button>
						<button
							class="filled"
							type="button"
							onclick={saveSmbAndScan}
							disabled={sourceBusy !== null}
						>
							{#if sourceBusy === 'save'}<Loader2 size={14} class="spin" />{:else}<RefreshCw size={14} />{/if}
							{sourceBusy === 'save' ? 'Saving…' : 'Save & scan library'}
						</button>
					</div>

					{#if smbTest?.ok}
						<div class="notice info slim" role="status">
							<PlugZap size={14} />
							<span>
								{smbTestSummary}
								{#if smbTest.displayPath}<span class="muted"> · {smbTest.displayPath}</span>{/if}
							</span>
						</div>
					{:else if smbTest?.error}
						<div class="notice slim" role="alert">
							<TriangleAlert size={14} />
							<span>{smbTest.error}</span>
						</div>
					{/if}
					{#if smbNoticeError}
						<div class="notice slim" role="alert">
							<TriangleAlert size={14} />
							<span>{smbNoticeError}</span>
						</div>
					{/if}
				</div>
			{/if}
		{/if}

		<div class="settingrow">
			<div class="settingtext">
				<strong>Scan status</strong>
				<small>
					{#if status?.scanning}
						Scanning the library now…
					{:else if status?.lastScan}
						Last scan {formatDateTime(status.lastScan.finishedAt)} · {status.lastScan.added} added ·
						{status.lastScan.updated} updated · {status.lastScan.removed} removed ·
						{status.lastScan.errors} errors
					{:else}
						No scan has run yet.
					{/if}
				</small>
			</div>
			<div class="settingcontrol">
				<span class="pill">{formatCount(status?.tracks ?? 0)} tracks</span>
				<span class="pill">{formatBytes(status?.totalSizeBytes ?? 0)}</span>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Enrichment queue</strong>
				<small>Artwork and lyrics still waiting to be matched.</small>
			</div>
			<div class="settingcontrol">
				<span class="badge">{(status?.pendingArtwork ?? 0)} artwork</span>
				<span class="badge">{(status?.pendingLyrics ?? 0)} lyrics</span>
			</div>
		</div>
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><FolderTree size={17} /></span>
			<div>
				<h2>Recognition &amp; File Organization</h2>
				<p>Auto-match new tracks and keep the music folder tidy.</p>
			</div>
			<span class="badge {writable ? 'ok' : 'warn'}" style="margin-left:auto">
				{activePath} · {writable ? 'Writable' : readOnlyLabel}
			</span>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Auto-recognize new tracks</strong>
				<small>
					Query enabled providers and LRCLIB for newly scanned tracks. Locked tracks are never
					overwritten.
				</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.autoRecognize}
					type="button"
					onclick={() => toggleSetting('autoRecognize')}
					disabled={settingsStore.saving}
					aria-pressed={settingsStore.value.autoRecognize}
					aria-label="Auto-recognize new tracks"
				></button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Write edited tags to audio files</strong>
				<small>
					Embed saved metadata and cover art into audio files on disk.
					{#if !writable}{readOnlyHint}; database metadata still saves normally.{/if}
				</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.writeTagsToFiles}
					type="button"
					onclick={() => toggleSetting('writeTagsToFiles')}
					disabled={settingsStore.saving || !writable}
					aria-pressed={settingsStore.value.writeTagsToFiles}
					aria-label="Write edited tags to audio files"
					title={!writable ? readOnlyHint : ''}
				></button>
				{#if !writable}<span class="ro-tag">{readOnlyTag}</span>{/if}
			</div>
		</div>

		<div class="settingrow stack">
			<div class="settingtext">
				<strong>File organize naming template</strong>
				<small>
					Tokens are replaced with track tags. Use slash-separated folders and a final filename.
				</small>
			</div>
			<div class="templateeditor">
				<input
					bind:this={templateInput}
					bind:value={template}
					oninput={() => (templateTouched = true)}
					onblur={saveTemplate}
					onkeydown={(event) => {
						if (event.key === 'Enter') event.currentTarget.blur();
					}}
					spellcheck="false"
					aria-label="File organize naming template"
					maxlength="240"
				/>
				<div class="templatechips">
					{#each ORGANIZE_TOKENS as token (token)}
						<button
							class="tokenchip"
							type="button"
							onmousedown={(event) => event.preventDefault()}
							onclick={() => insertToken(token)}
						>
							{token}
						</button>
					{/each}
				</div>
				<div class="templatepreview mono">
					<span class="muted">→</span>
					<span class="accent">{templatePreview}</span>
				</div>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Prune empty folders after move</strong>
				<small>Remove empty parent directories inside the library after moving or renaming tracks.</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.pruneEmptyDirs}
					type="button"
					onclick={() => toggleSetting('pruneEmptyDirs')}
					disabled={settingsStore.saving || !writable}
					aria-pressed={settingsStore.value.pruneEmptyDirs}
					aria-label="Prune empty folders after move"
					title={!writable ? readOnlyHint : ''}
				></button>
				{#if !writable}<span class="ro-tag">{readOnlyTag}</span>{/if}
			</div>
		</div>
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><Download size={17} /></span>
			<div>
				<h2>Downloads &amp; Acquisition</h2>
				<p>Defaults for server-side YouTube and Spotify downloads.</p>
			</div>
			<span class="badge {writable ? 'ok' : 'warn'}" style="margin-left:auto">
				{activePath} · {writable ? 'Writable' : readOnlyLabel}
			</span>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Preferred download audio format</strong>
				<small>Pre-selected on Discover; can still be overridden per search.</small>
			</div>
			<div class="settingcontrol">
				<select
					bind:value={downloadFormat}
					onchange={saveDownloadFormat}
					aria-label="Preferred download audio format"
					style="width:auto;min-width:96px"
				>
					{#each downloadFormats as value (value)}
						<option value={value}>{value.toUpperCase()}</option>
					{/each}
				</select>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Auto-match downloaded tracks</strong>
				<small>
					Automatically run MusicBrainz/iTunes/Deezer + LRCLIB recognition on newly downloaded
					tracks.
				</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.autoMatchDownloads}
					type="button"
					onclick={() => toggleSetting('autoMatchDownloads')}
					disabled={settingsStore.saving}
					aria-pressed={settingsStore.value.autoMatchDownloads}
					aria-label="Auto-match downloaded tracks"
				></button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Organize downloaded tracks into album folders</strong>
				<small>
					Move downloaded tracks using your File organize naming template after import.
					{#if !writable}{readOnlyHint}; downloads cannot be organized.{/if}
				</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.organizeDownloads}
					type="button"
					onclick={() => toggleSetting('organizeDownloads')}
					disabled={settingsStore.saving || !writable}
					aria-pressed={settingsStore.value.organizeDownloads}
					aria-label="Organize downloaded tracks into album folders"
					title={!writable ? readOnlyHint : ''}
				></button>
				{#if !writable}<span class="ro-tag">{readOnlyTag}</span>{/if}
			</div>
		</div>

		<div class="settingrow stack">
			<div class="settingtext">
				<strong><KeyRound size={12} style="vertical-align:-1px;margin-right:4px" />spotDL Spotify API Credentials</strong>
				<small>Optional personal Spotify app credentials to avoid shared spotDL rate limits.</small>
			</div>
			<div class="spotifycreds">
				<label>
					Client ID
					<input bind:value={spotifyClientId} placeholder="Spotify client ID" autocomplete="off" />
				</label>
				<label>
					Client Secret
					<span class="secretinput">
						<input
							bind:value={spotifyClientSecret}
							type={revealSecret ? 'text' : 'password'}
							placeholder={hasSpotifySecret ? 'Saved — enter a new secret to replace' : 'Optional client secret'}
							autocomplete="new-password"
						/>
						<button
							class="iconbtn"
							type="button"
							onclick={() => (revealSecret = !revealSecret)}
							aria-label={revealSecret ? 'Hide client secret' : 'Reveal client secret'}
							title={revealSecret ? 'Hide secret' : 'Reveal secret'}
						>
							{#if revealSecret}<EyeOff size={14} />{:else}<Eye size={14} />{/if}
						</button>
					</span>
				</label>
				<div class="credentialactions">
					<button class="tonal" type="button" onclick={saveSpotifyCredentials} disabled={savingSpotify}>
						{#if savingSpotify}<Loader2 size={13} class="spin" />{:else}<KeyRound size={13} />{/if}
						{savingSpotify ? 'Saving…' : 'Save credentials'}
					</button>
					{#if hasSpotifySecret}<span class="badge ok">Saved</span>{/if}
					<span class="muted" style="font-size:9.5px">The secret is stored server-side and never shown again.</span>
				</div>
			</div>
		</div>

		<div class="settingrow stack">
			<div class="settingtext">
				<strong><Cookie size={12} style="vertical-align:-1px;margin-right:4px" />YouTube cookies (cookies.txt)</strong>
				<small>
					Sign in to YouTube in a browser and export youtube.com cookies with the "Get cookies.txt
					LOCALLY" extension, then upload or paste them here. Used by yt-dlp and spotDL to bypass bot
					checks; stored server-side and never shown again.
				</small>
			</div>
			<div class="spotifycreds">
				<label for="youtube-cookies-file" style="grid-column: 1 / -1">
					Upload cookies.txt
					<input
						id="youtube-cookies-file"
						type="file"
						accept=".txt,text/plain"
						onchange={readCookieFile}
					/>
				</label>
				<textarea
					bind:value={cookieText}
					rows="5"
					placeholder="# Netscape HTTP Cookie File"
					aria-label="YouTube cookies.txt contents"
					spellcheck="false"
					autocomplete="off"
					style="grid-column: 1 / -1;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:11px"
				></textarea>
				<div class="credentialactions">
					<button
						class="tonal"
						type="button"
						onclick={saveCookies}
						disabled={savingCookies || !cookieText.trim()}
						aria-label="Save YouTube cookies"
					>
						{#if savingCookies}<Loader2 size={13} class="spin" />{:else}<Cookie size={13} />{/if}
						{savingCookies ? 'Saving…' : 'Save cookies'}
					</button>
					{#if cookieStatus?.present}
						<button
							class="tonal"
							type="button"
							onclick={removeCookies}
							disabled={removingCookies}
							aria-label="Remove YouTube cookies"
						>
							{#if removingCookies}<Loader2 size={13} class="spin" />{:else}<Trash2 size={13} />{/if}
							{removingCookies ? 'Removing…' : 'Remove'}
						</button>
					{/if}
					<span class="badge {cookieStatus?.present ? 'ok' : 'warn'}" aria-live="polite">
						{cookieStatusLabel}
					</span>
				</div>
				{#if cookieStatus?.pairingToken}
					<div class="credentialactions" style="flex-direction:column;align-items:stretch;gap:6px">
						<strong style="font-size:11px">Extension pairing token</strong>
						<div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;min-width:0">
							<code
								aria-label="Extension pairing token"
								style="flex:1 1 220px;min-width:0;overflow:auto;white-space:nowrap;padding:6px 8px;border:1px solid var(--line);border-radius:8px;background:var(--surface-high);font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:10.5px"
							>{cookieStatus.pairingToken}</code>
							<button
								class="tonal"
								type="button"
								onclick={copyPairingToken}
								aria-label="Copy extension pairing token"
							>
								<Copy size={13} />
								Copy
							</button>
						</div>
						<span class="muted" style="font-size:9.5px">
							Paste this token into the Hitori Cookie Sync browser extension along with this
							server's URL. The same token authorizes YouTube and Spotify cookie sync.
						</span>
					</div>
				{/if}
			</div>
		</div>

		<div class="settingrow stack">
			<div class="settingtext">
				<strong><Cookie size={12} style="vertical-align:-1px;margin-right:4px" />Spotify cookies</strong>
				<small>
					Sync your logged-in Spotify cookies with the Hitori Cookie Sync extension, or paste an
					exported <code>cookies.json</code> / Netscape <code>cookies.txt</code>. Obscura can then load
					full Spotify playlists beyond the 100-track unauthenticated limit without Spotify API keys.
				</small>
			</div>
			<div class="spotifycreds">
				<label for="spotify-cookies-file" style="grid-column: 1 / -1">
					Upload cookies.json or cookies.txt
					<input
						id="spotify-cookies-file"
						type="file"
						accept=".json,.txt,application/json,text/plain"
						onchange={readSpotifyCookieFile}
					/>
				</label>
				<textarea
					bind:value={spotifyCookieText}
					rows="5"
					placeholder={`[{"name":"sp_dc","value":"…","domain":"spotify.com"}] or # Netscape HTTP Cookie File`}
					aria-label="Spotify cookies contents"
					spellcheck="false"
					autocomplete="off"
					style="grid-column: 1 / -1;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:11px"
				></textarea>
				<div class="credentialactions">
					<button
						class="tonal"
						type="button"
						onclick={saveSpotifyCookies}
						disabled={savingSpotifyCookies || !spotifyCookieText.trim()}
						aria-label="Save Spotify cookies"
					>
						{#if savingSpotifyCookies}<Loader2 size={13} class="spin" />{:else}<Cookie size={13} />{/if}
						{savingSpotifyCookies ? 'Saving…' : 'Save cookies'}
					</button>
					{#if spotifyCookieStatus?.present}
						<button
							class="tonal"
							type="button"
							onclick={removeSpotifyCookies}
							disabled={removingSpotifyCookies}
							aria-label="Remove Spotify cookies"
						>
							{#if removingSpotifyCookies}<Loader2 size={13} class="spin" />{:else}<Trash2 size={13} />{/if}
							{removingSpotifyCookies ? 'Removing…' : 'Remove'}
						</button>
					{/if}
					<span class="badge {spotifyCookieBadge}" aria-live="polite">
						{spotifyCookieStatusLabel}
					</span>
				</div>
				{#if spotifyCookieStatus?.present && !spotifyCookieStatus.hasAuthCookie}
					<p class="muted" style="margin:0;grid-column:1 / -1;font-size:9.5px">
						The <code>sp_dc</code> auth cookie was not found. Playlists stay capped at 100 tracks
						until you sync while signed in to Spotify.
					</p>
				{/if}
			</div>
		</div>
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><Sparkles size={17} /></span>
			<div>
				<h2>Metadata enrichment</h2>
				<p>Fetch missing artwork and lyrics from public sources.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Fetch missing artwork</strong>
				<small>Look up album covers automatically during scans and enrichment passes.</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.autoFetchArtwork}
					type="button"
					onclick={() => toggleSetting('autoFetchArtwork')}
					disabled={settingsStore.saving}
					aria-pressed={settingsStore.value.autoFetchArtwork}
					aria-label="Fetch missing artwork"
				></button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Fetch missing lyrics</strong>
				<small>Search for synced or plain lyrics when a track has none embedded.</small>
			</div>
			<div class="settingcontrol">
				<button
					class="switch"
					class:on={settingsStore.value.autoFetchLyrics}
					type="button"
					onclick={() => toggleSetting('autoFetchLyrics')}
					disabled={settingsStore.saving}
					aria-pressed={settingsStore.value.autoFetchLyrics}
					aria-label="Fetch missing lyrics"
				></button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Fetch now</strong>
				<small>Run one enrichment pass immediately for a handful of missing items.</small>
			</div>
			<div class="settingcontrol">
				<button class="tonal" type="button" onclick={enrichMetadata} disabled={enriching}>
					{#if enriching}<Loader2 size={13} class="spin" />{:else}<Wand2 size={13} />{/if}
					{enriching ? 'Starting…' : 'Fetch missing'}
				</button>
			</div>
		</div>

		{#if settingsStore.error}
			<p class="formerror" role="alert">{settingsStore.error}</p>
		{/if}
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><RefreshCw size={17} /></span>
			<div>
				<h2>Scrobbling</h2>
				<p>When a play is counted toward your listening statistics.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Scrobble threshold</strong>
				<small>
					Seconds of actual playback before a play is recorded. Paused and skipped time is
					excluded. Between 5 and 300 seconds.
				</small>
			</div>
			<div class="settingcontrol">
				<input
					type="number"
					min="5"
					max="300"
					step="1"
					style="width:96px"
					value={settingsStore.value.scrobbleThresholdSecs}
					onchange={saveThreshold}
					aria-label="Scrobble threshold in seconds"
				/>
				<span class="muted" style="font-size:10px">sec</span>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Last played</strong>
				<small>Tracks are scrobbled once per playback session automatically.</small>
			</div>
			<div class="settingcontrol">
				<span class="pill">web source</span>
			</div>
		</div>
	</section>
</div>

<Modal open={browseOpen} title="Browse SMB share" wide onclose={() => (browseOpen = false)}>
	<div class="modalbody smbbrowser">
		<div class="breadcrumbs">
			<button type="button" onclick={() => void loadBrowseDir('')} title={smbShare || 'Share root'}>
				{smbShare || 'Share root'}
			</button>
			{#each browseCrumbs as crumb (crumb.path)}
				<span class="sep"><ChevronRight size={11} /></span>
				<button type="button" onclick={() => void loadBrowseDir(crumb.path)} title={crumb.path}>
					{crumb.name}
				</button>
			{/each}
		</div>

		<div class="browsebar">
			<button
				class="outlined"
				type="button"
				onclick={goUp}
				disabled={browseLoading || !browseDir || browseDir.parentPath === null}
			>
				<ChevronUp size={13} /> Up
			</button>
			<span class="pill">{formatCount(browseDir?.audioCount ?? 0)} audio</span>
			<code class="browsepath">{browseDir?.path || '/'}</code>
		</div>

		{#if browseLoading}
			<div class="loadingline"><Loader2 size={14} class="spin" /> Loading folders…</div>
		{:else if browseError}
			<div class="notice slim" role="alert">
				<TriangleAlert size={14} />
				<span>{browseError}</span>
			</div>
		{:else if browseDir}
			{#if browseDir.directories.length}
				<div class="smbdirs">
					{#each browseDir.directories as directory (directory.path)}
						<button class="smbdir" type="button" onclick={() => void loadBrowseDir(directory.path)}>
							<FolderOpen size={15} />
							<span class="smbdiname">{directory.name}</span>
							<ChevronRight size={13} class="muted" />
						</button>
					{/each}
				</div>
			{:else}
				<p class="muted" style="font-size:11px;margin:6px 0">No subfolders in this directory.</p>
			{/if}
		{/if}

		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (browseOpen = false)}>Cancel</button>
			<button class="filled" type="button" onclick={selectBrowsedFolder} disabled={!browseDir || browseLoading}>
				Select this folder
			</button>
		</div>
	</div>
</Modal>

