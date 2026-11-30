<script lang="ts">
	import { onMount } from 'svelte';
	import {
		Database,
		Disc3,
		Download,
		FileText,
		Globe,
		HardDrive,
		Info,
		Loader2,
		Music2,
		Search,
		ShieldCheck
	} from 'lucide-svelte';
	import { api, type Provider } from '$lib/stores/api';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { toast } from '$lib/stores/toast.svelte';

	let providers = $state<Provider[]>([]);
	let loading = $state(true);
	let error = $state('');
	let toggling = $state<string | null>(null);

	const localProvider = $derived(providers.find((provider) => provider.kind === 'library') ?? null);
	const metadataProviders = $derived(
		providers.filter((provider) => ['metadata', 'lyrics'].includes(provider.kind))
	);
	const acquisitionProviders = $derived(
		providers.filter((provider) =>
			['search', 'download', 'acquisition', 'downloader'].includes(provider.kind)
		)
	);
	const hasSpotifySecret = $derived(settingsStore.value.hasSpotifyClientSecret);

	onMount(() => {
		if (!settingsStore.loaded) void settingsStore.load();
		void load();
	});

	async function load() {
		loading = true;
		error = '';
		try {
			const result = await api.providers();
			providers = result.providers;
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load providers';
		} finally {
			loading = false;
		}
	}

	function statusLabel(provider: Provider) {
		if (provider.status === 'unavailable') return 'Unavailable';
		if (provider.status === 'planned') return 'Planned';
		if (provider.kind === 'acquisition' || provider.kind === 'downloader') {
			return provider.enabled ? 'Active' : 'Unavailable';
		}
		return provider.enabled ? 'Active' : 'Disabled';
	}

	function statusClass(provider: Provider) {
		if (provider.status === 'unavailable') return 'warn';
		if (provider.status === 'planned') return '';
		return provider.enabled ? 'ok' : 'warn';
	}

	function iconFor(provider: Provider) {
		if (provider.id === 'local-library') return HardDrive;
		if (provider.id === 'musicbrainz') return Music2;
		if (provider.id === 'itunes') return Disc3;
		if (provider.id === 'deezer') return Search;
		if (provider.id === 'lrclib') return FileText;
		if (provider.id === 'obscura-browser') return Globe;
		if (provider.id === 'yt-dlp') return Download;
		if (provider.id === 'spotdl') return Music2;
		if (provider.kind === 'library') return Database;
		return ShieldCheck;
	}

	async function toggle(provider: Provider) {
		if (!provider.configurable || toggling) return;
		toggling = provider.id;
		try {
			const result = await api.setProvider(provider.id, !provider.enabled);
			providers = result.providers;
			toast.success(`${provider.name} ${provider.enabled ? 'disabled' : 'enabled'}`);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : `Could not update ${provider.name}`);
		} finally {
			toggling = null;
		}
	}
</script>

<div class="pagetitle">
	<h1>Providers</h1>
	<p>
		Local playback works 100% offline. Metadata, lyrics, and acquisition tools are optional and can
		be paused at any time; missing server binaries show as unavailable.
	</p>
</div>

<div class="notice info" style="margin-bottom:16px">
	<ShieldCheck size={15} />
	<span>
		Recognition, editing, downloads, and local playback work independently. Hitori only contacts
		providers that are enabled below, and never downloads or modifies files without an explicit
		action.
	</span>
</div>

{#if loading}
	<div class="loadingline">Loading providers…</div>
{:else if error}
	<div class="notice" role="alert">{error}</div>
{:else}
	{#if localProvider}
		{@const LocalIcon = iconFor(localProvider)}
		<div class="sectionline"><h2>Local library</h2></div>
		<div class="providergrid">
			<article class="providercard">
				<span class="providericon"><LocalIcon size={18} /></span>
				<div class="providerbody">
					<div class="providerhead">
						<strong>{localProvider.name}</strong>
						<span class="badge ok">Active</span>
					</div>
					<p>{localProvider.description || 'Browses and streams the music on this server.'}</p>
					<div class="capabilities">
						{#each localProvider.capabilities as capability (capability)}
							<span class="pill">{capability}</span>
						{/each}
					</div>
				</div>
				<div class="providercontrol">
					<button
						class="switch on"
						type="button"
						disabled
						aria-pressed="true"
						aria-label="Local library is always active"
					></button>
					<a class="outlined" href="/settings?tab=general" style="padding:6px 10px;font-size:10px">
						Manage
					</a>
				</div>
			</article>
		</div>
	{/if}

	<div class="sectionline"><h2>Metadata &amp; Lyrics Providers</h2></div>
	<div class="settingsgrid">
		{#each metadataProviders as provider (provider.id)}
			{@const Icon = iconFor(provider)}
			<article class="providercard">
				<span class="providericon"><Icon size={18} /></span>
				<div class="providerbody">
					<div class="providerhead">
						<strong>{provider.name}</strong>
						<span class="badge {statusClass(provider)}">{statusLabel(provider)}</span>
					</div>
					<p>{provider.description || 'Optional metadata and lyrics enrichment provider.'}</p>
					<div class="capabilities">
						{#each provider.capabilities as capability (capability)}
							<span class="pill">{capability}</span>
						{/each}
					</div>
				</div>
				<div class="providercontrol">
					<button
						class="switch"
						class:on={provider.enabled}
						type="button"
						onclick={() => toggle(provider)}
						disabled={!provider.configurable || toggling !== null}
						aria-pressed={provider.enabled}
						aria-label={`${provider.enabled ? 'Disable' : 'Enable'} ${provider.name}`}
						title={`${provider.enabled ? 'Disable' : 'Enable'} ${provider.name}`}
					></button>
					{#if toggling === provider.id}<Loader2 size={13} class="spin" />{/if}
				</div>
			</article>
		{/each}
	</div>

	<div class="sectionline"><h2>Search &amp; Acquisition</h2></div>
	{#if acquisitionProviders.length}
		<div class="settingsgrid">
			{#each acquisitionProviders as provider (provider.id)}
				{@const Icon = iconFor(provider)}
				<article class="providercard">
					<span class="providericon"><Icon size={18} /></span>
					<div class="providerbody">
						<div class="providerhead">
							<strong>{provider.name}</strong>
							<span class="badge {statusClass(provider)}">{statusLabel(provider)}</span>
							{#if provider.version}
								<span class="versionpill" title={`Detected ${provider.version}`}>{provider.version}</span>
							{/if}
							{#if provider.id === 'spotdl' && hasSpotifySecret}
								<span class="badge ok" title="Custom Spotify API credentials are saved">Custom API key</span>
							{/if}
						</div>
						<p>{provider.description || 'Server-side acquisition provider.'}</p>
						<div class="capabilities">
							{#each provider.capabilities as capability (capability)}
								<span class="pill">{capability}</span>
							{/each}
						</div>
						{#if provider.id === 'obscura-browser'}
							<a class="textbtn providerlink" href="/discover">
								<Globe size={12} /> Open Discover →
							</a>
						{/if}
					</div>
					<div class="providercontrol">
						<button
							class="switch"
							class:on={provider.enabled}
							type="button"
							onclick={() => toggle(provider)}
							disabled={!provider.configurable || toggling !== null}
							aria-pressed={provider.enabled}
							aria-label={`${provider.enabled ? 'Disable' : 'Enable'} ${provider.name}`}
							title={`${provider.enabled ? 'Disable' : 'Enable'} ${provider.name}`}
						></button>
						{#if toggling === provider.id}<Loader2 size={13} class="spin" />{/if}
					</div>
				</article>
			{/each}
		</div>
	{:else}
		<div class="emptystate">
			<Database size={22} />
			<strong>No acquisition providers</strong>
			<span>Install Obscura, yt-dlp, or spotDL on the server to enable downloads.</span>
		</div>
	{/if}

	<div class="notice" style="margin-top:16px">
		<Info size={15} />
		<span>
			Obscura, yt-dlp, and spotDL run server-side inside Hitori. Completed downloads are imported
			into <code>/music</code> and automatically matched through Hitori’s recognition, lyrics, and
			folder organization pipeline.
		</span>
	</div>
{/if}
