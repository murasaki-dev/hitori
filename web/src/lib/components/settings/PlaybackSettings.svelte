<script lang="ts">
	import { onMount, tick } from 'svelte';
	import {
		Cast,
		Loader2,
		Monitor,
		Pause,
		Play,
		RefreshCw,
		Smartphone,
		Wifi
	} from 'lucide-svelte';
	import { api, type CastDiscover, type Device, type MediaBridgeClient } from '$lib/stores/api';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { timeAgo } from '$lib/format';

	let cast = $state<CastDiscover | null>(null);
	let bridgeClients = $state<MediaBridgeClient[]>([]);
	let bridgeStatuses = $state<Record<string, { label: string; detail?: string } | undefined>>({});
	let bridgeLoading = $state(false);
	let bridgeListError = $state('');
	let bridgeFormError = $state('');
	let bridgeFieldError = $state<'name' | 'url' | null>(null);
	let bridgeNotice = $state('');
	let bridgeNameInput = $state<HTMLInputElement | null>(null);
	let bridgeFormTrigger: HTMLButtonElement;
	let bridgeRemoveButton = $state<HTMLButtonElement | null>(null);
	let bridgeAddButton = $state<HTMLButtonElement | null>(null);
	let bridgeBusy = $state(false);
	let bridgeDraft = $state<{ id?: string; name: string; url: string } | null>(null);
	let bridgeDelete = $state<MediaBridgeClient | null>(null);
	let discovering = $state(false);
	let devices = $state<Device[]>([]);
	let devicesLoading = $state(false);
	let busy = $state<string | null>(null);
	let baseUrl = $state(appearanceStore.value.publicBaseUrl);
	let savingBase = $state(false);
	let castError = $state('');
	let baseSynced = false;

	$effect(() => {
		if (baseSynced || !appearanceStore.loaded) return;
		baseUrl = appearanceStore.value.publicBaseUrl;
		baseSynced = true;
	});

	onMount(() => {
		void loadDevices();
		void discover();
		void loadBridge();
	});

	async function checkBridge(client: MediaBridgeClient) {
		const { id } = client;
		bridgeStatuses[id] = undefined;
		try {
			const status = await api.mediaBridgeStatus(id);
			if (!bridgeClients.includes(client)) return;
			bridgeStatuses[id] = {
				label: !status.configured ? 'Not configured' : status.available ? 'Reachable' : 'Unreachable',
				detail: status.configured && !status.available ? status.error : undefined
			};
		} catch (error) {
			if (!bridgeClients.includes(client)) return;
			bridgeStatuses[id] = { label: 'Could not check', detail: error instanceof Error ? error.message : undefined };
		}
	}

	async function loadBridge() {
		bridgeLoading = true;
		bridgeListError = '';
		try {
			bridgeClients = (await api.mediaBridgeClients()).clients;
			bridgeStatuses = {};
			for (const client of bridgeClients) void checkBridge(client);
		} catch (error) {
			bridgeListError = error instanceof Error ? error.message : 'Could not load MediaBridge endpoints.';
		} finally {
			bridgeLoading = false;
		}
	}

	async function editBridge(event: MouseEvent, client?: MediaBridgeClient) {
		bridgeFormTrigger = event.currentTarget as HTMLButtonElement;
		bridgeFormError = '';
		bridgeFieldError = null;
		bridgeNotice = '';
		bridgeDraft = client ? { id: client.id, name: client.name, url: client.url } : { name: '', url: '' };
		await tick();
		bridgeNameInput?.focus();
	}

	async function restoreBridgeFormFocus() {
		await tick();
		const trigger = bridgeFormTrigger?.isConnected ? bridgeFormTrigger : bridgeAddButton;
		trigger?.focus();
	}

	async function cancelBridgeEdit() {
		bridgeDraft = null;
		await restoreBridgeFormFocus();
	}

	async function saveBridge(event: SubmitEvent) {
		event.preventDefault();
		if (!bridgeDraft || bridgeBusy) return;
		const { id, name, url } = bridgeDraft;
		const body = { name: name.trim(), url: url.trim() };
		const parsed = URL.canParse(body.url) ? new URL(body.url) : null;
		bridgeFieldError = null;
		if (!body.name) {
			bridgeFieldError = 'name';
			bridgeFormError = 'Enter an endpoint name.';
			bridgeNameInput?.focus();
			return;
		}
		if (!parsed || !['http:', 'https:'].includes(parsed.protocol) || !/^https?:\/\//i.test(body.url) ||
			parsed.username || parsed.password || parsed.pathname !== '/' || parsed.search || parsed.hash) {
			bridgeFieldError = 'url';
			bridgeFormError = 'Enter an HTTP or HTTPS origin with a host and optional port. Leave out the path, query, fragment, and credentials.';
			return;
		}
		bridgeBusy = true;
		bridgeFormError = '';
		try {
			if (id) await api.updateMediaBridgeClient(id, body);
			else await api.createMediaBridgeClient(body);
			bridgeNotice = `Saved ${body.name}.`;
			bridgeDraft = null;
			await loadBridge();
		} catch (error) {
			bridgeFormError = error instanceof Error ? error.message : 'Could not save this endpoint.';
		} finally {
			bridgeBusy = false;
			if (!bridgeDraft) await restoreBridgeFormFocus();
		}
	}

	async function confirmBridgeRemoval(event: MouseEvent, client: MediaBridgeClient) {
		bridgeFormTrigger = event.currentTarget as HTMLButtonElement;
		bridgeFormError = '';
		bridgeNotice = '';
		bridgeDelete = client;
		await tick();
		bridgeRemoveButton?.focus();
	}

	async function cancelBridgeRemoval() {
		bridgeDelete = null;
		await restoreBridgeFormFocus();
	}

	async function deleteBridge() {
		if (!bridgeDelete || bridgeBusy) return;
		bridgeBusy = true;
		bridgeFormError = '';
		try {
			await api.deleteMediaBridgeClient(bridgeDelete.id);
			bridgeNotice = `Removed ${bridgeDelete.name}.`;
			bridgeDelete = null;
			await loadBridge();
		} catch (error) {
			bridgeFormError = error instanceof Error ? error.message : 'Could not remove this endpoint.';
		} finally {
			bridgeBusy = false;
			if (!bridgeDelete) await restoreBridgeFormFocus();
		}
	}

	async function discover() {
		discovering = true;
		castError = '';
		try {
			cast = await api.discoverCast();
		} catch (caught) {
			castError = caught instanceof Error ? caught.message : 'Could not discover Cast receivers';
			cast = null;
		} finally {
			discovering = false;
		}
	}

	async function pair(receiver: { id?: string; name?: string; model?: string }) {
		if (!receiver.id) return;
		busy = receiver.id;
		try {
			const result = await api.pairCast(receiver.id);
			toast.success(`Paired ${result.name}`);
			await discover();
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not pair this receiver');
		} finally {
			busy = null;
		}
	}

	async function unpair(id: string) {
		busy = id;
		try {
			const result = await api.unpairCast(id);
			if (result.warning) toast.push(result.warning);
			else toast.success('Receiver unpaired');
			await discover();
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not unpair this receiver');
		} finally {
			busy = null;
		}
	}

	async function saveBaseUrl() {
		const value = baseUrl.trim().replace(/\/+$/, '');
		if (value && !/^https?:\/\//i.test(value)) {
			toast.error('Public base URL must start with http:// or https://');
			return;
		}
		savingBase = true;
		try {
			appearanceStore.update({ publicBaseUrl: value }, { debounce: false });
			await appearanceStore.flush();
			baseUrl = appearanceStore.value.publicBaseUrl;
			toast.success(value ? 'Public base URL saved' : 'Public base URL cleared');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not save the URL');
		} finally {
			savingBase = false;
		}
	}

	async function loadDevices() {
		devicesLoading = true;
		try {
			devices = (await api.devices()).devices;
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not load companion devices');
		} finally {
			devicesLoading = false;
		}
	}

	async function sendDeviceCommand(device: Device, type: 'play' | 'pause') {
		busy = device.id;
		try {
			await api.deviceCommand(device.id, { type });
			toast.success(`${type === 'play' ? 'Play' : 'Pause'} sent to ${device.name}`);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not reach the device');
		} finally {
			busy = null;
		}
	}

	function receiverName(receiver: { name?: string; model?: string; id?: string }) {
		return receiver.name || receiver.model || receiver.id || 'Chromecast';
	}
</script>

<div class="settingsgrid">
	<section class="settingscard full">
		<div class="settingscardtitle bridge-title">
			<span class="tinticon"><Monitor size={17} /></span>
			<div>
				<h2>MediaBridge</h2>
				<p>Manage the endpoints that appear in Playback devices.</p>
			</div>
			<div class="bridge-add">
				<button class="tonal" type="button" bind:this={bridgeAddButton} onclick={(event) => editBridge(event)} disabled={bridgeBusy || bridgeLoading || !!bridgeDraft || !!bridgeDelete}>Add endpoint</button>
			</div>
		</div>
		{#if bridgeDraft}
			<form class="bridge-form" onsubmit={saveBridge}>
				<h3>{bridgeDraft.id ? 'Edit endpoint' : 'Add endpoint'}</h3>
				<label>
					<span>Name</span>
					<input bind:this={bridgeNameInput} aria-invalid={bridgeFieldError === 'name'} aria-describedby={bridgeFieldError === 'name' ? 'bridge-form-error' : undefined} bind:value={bridgeDraft.name} required disabled={bridgeBusy} placeholder="Living room" />
				</label>
				<label>
					<span>Endpoint URL</span>
					<input type="url" bind:value={bridgeDraft.url} required disabled={bridgeBusy} spellcheck="false" aria-invalid={bridgeFieldError === 'url'} aria-describedby={bridgeFieldError === 'url' ? 'bridge-url-hint bridge-form-error' : 'bridge-url-hint'} />
					<small id="bridge-url-hint" class="muted">Use a full HTTP or HTTPS URL the Hitori server can reach, such as <code>http://192.168.1.50:8765</code>. If Hitori runs in a container, <code>localhost</code> points to that container.</small>
				</label>
				<div class="bridge-actions">
					<button class="tonal" type="submit" disabled={bridgeBusy}>{bridgeBusy ? 'Saving…' : 'Save endpoint'}</button>
					<button class="textbtn" type="button" onclick={cancelBridgeEdit} disabled={bridgeBusy}>Cancel</button>
				</div>
				{#if bridgeFormError}<p class="formerror" id="bridge-form-error" role="alert">{bridgeFormError}</p>{/if}
			</form>
		{/if}
		{#if bridgeNotice}<p role="status">{bridgeNotice}</p>{/if}
		{#if bridgeLoading}
			<p role="status">Loading MediaBridge endpoints…</p>
		{:else if bridgeListError}
			<p class="formerror" role="alert">{bridgeListError}</p>
			<button class="textbtn" type="button" onclick={loadBridge}>Retry loading endpoints</button>
		{:else if !bridgeClients.length}
			<p class="muted">Not configured</p>
		{/if}
		{#each bridgeClients as client (client.id)}
			{@const status = bridgeStatuses[client.id]}
			<div class="devicecard bridge-row">
				<div class="devicetext">
					<strong>{client.name}</strong>
					<small>{client.url || 'No endpoint URL'}</small>
					{#if client.source === 'environment'}<small>Configured by the server environment · Read-only</small>{/if}
					<small role="status">{status?.label ?? 'Checking reachability…'}{#if status?.detail} · {status.detail}{/if}</small>
				</div>
				<div class="bridge-actions">
					<button class="textbtn" type="button" aria-label={`Check ${client.name} reachability again`} onclick={() => checkBridge(client)} disabled={!status || bridgeBusy || !!bridgeDraft || !!bridgeDelete}>Retry</button>
					{#if client.source === 'settings'}
						<button class="outlined" type="button" aria-label={`Edit ${client.name}`} onclick={(event) => editBridge(event, client)} disabled={bridgeBusy || !!bridgeDraft || !!bridgeDelete}>Edit</button>
						<button class="textbtn" type="button" aria-label={`Remove ${client.name}`} onclick={(event) => confirmBridgeRemoval(event, client)} disabled={bridgeBusy || !!bridgeDraft || !!bridgeDelete}>Remove</button>
					{/if}
				</div>
				{#if bridgeDelete?.id === client.id}
					<div class="bridge-confirm">
						<p>Remove {client.name} from Playback devices?</p>
						<div class="bridge-actions">
							<button class="outlined" type="button" onclick={deleteBridge} disabled={bridgeBusy}>{bridgeBusy ? 'Removing…' : 'Remove endpoint'}</button>
							<button class="textbtn" type="button" bind:this={bridgeRemoveButton} onclick={cancelBridgeRemoval} disabled={bridgeBusy}>Cancel</button>
						</div>
						{#if bridgeFormError}<p class="formerror" role="alert">{bridgeFormError}</p>{/if}
					</div>
				{/if}
			</div>
		{/each}
	</section>
	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><Wifi size={17} /></span>
			<div>
				<h2>Public base URL</h2>
				<p>How Cast receivers and other LAN devices reach this server.</p>
			</div>
		</div>

		<div class="settingrow stack">
			<div class="settingtext">
				<strong>Server URL</strong>
				<small>
					Use the address other devices can reach, for example <code>http://192.168.1.20:8100</code>.
					Leave blank to auto-detect from the request host. <code>HITORI_PUBLIC_URL</code> overrides this.
				</small>
			</div>
			<div class="inlineinput">
				<input
					bind:value={baseUrl}
					placeholder="http://192.168.1.20:8100"
					aria-label="Public base URL"
					spellcheck="false"
				/>
				<button class="tonal" type="button" onclick={saveBaseUrl} disabled={savingBase}>
					{savingBase ? 'Saving…' : 'Save'}
				</button>
			</div>
		</div>
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><Smartphone size={17} /></span>
			<div>
				<h2>Companion devices</h2>
				<p>Registered clients that poll for playback commands.</p>
			</div>
			<div style="margin-left:auto">
				<button class="textbtn" type="button" onclick={loadDevices} disabled={devicesLoading}>
					<RefreshCw size={13} class={devicesLoading ? 'spin' : ''} /> Refresh
				</button>
			</div>
		</div>

		{#if devicesLoading && !devices.length}
			<p class="muted" style="font-size:11px">Loading devices…</p>
		{:else if devices.length}
			{#each devices as device (device.id)}
				<div class="devicecard">
					<span class="deviceicon"><Smartphone size={15} /></span>
					<span class="devicetext">
						<strong>{device.name}</strong>
						<small>
							{device.kind} · {device.online ? 'online' : `seen ${timeAgo(device.lastSeen)}`}
						</small>
					</span>
					<span class="badge {device.online ? 'ok' : ''}">{device.online ? 'Online' : 'Offline'}</span>
					<button
						class="iconbtn"
						type="button"
						onclick={() => sendDeviceCommand(device, 'play')}
						disabled={busy === device.id}
						aria-label={`Send play to ${device.name}`}
						title="Send play"
					>
						<Play size={13} />
					</button>
					<button
						class="iconbtn"
						type="button"
						onclick={() => sendDeviceCommand(device, 'pause')}
						disabled={busy === device.id}
						aria-label={`Send pause to ${device.name}`}
						title="Send pause"
					>
						<Pause size={13} />
					</button>
				</div>
			{/each}
			<p class="muted" style="font-size:9.5px;margin:8px 0 0">
				Commands queue on the server until the companion polls for its next heartbeat.
			</p>
		{:else}
			<p class="muted" style="font-size:11px">
				No companion devices registered yet. Companion clients appear here after calling
				<code>/api/devices/register</code>.
			</p>
		{/if}
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><Cast size={17} /></span>
			<div>
				<h2>Chromecast</h2>
				<p>Discover and pair Google Cast receivers on your network.</p>
			</div>
			<div style="margin-left:auto">
				<button class="tonal" type="button" onclick={discover} disabled={discovering}>
					{#if discovering}<Loader2 size={13} class="spin" />{:else}<Cast size={13} />{/if}
					{discovering ? 'Discovering…' : 'Discover receivers'}
				</button>
			</div>
		</div>

		{#if cast && !cast.available}
			<div class="notice" style="margin-bottom:10px">
				<Monitor size={15} />
				<span>
					The Chromecast bridge is not available on this server. Install the PyChromecast bridge and
					set <code>HITORI_CAST_PYTHON</code> / <code>HITORI_CAST_SCRIPT</code> to enable discovery.
				</span>
			</div>
		{/if}
		{#if castError}
			<p class="formerror" role="alert">{castError}</p>
		{/if}

		{#if cast?.paired?.length}
			<h3 style="font-size:11px;letter-spacing:1px;text-transform:uppercase;color:var(--muted)">
				Paired receivers
			</h3>
			{#each cast.paired as receiver (receiver.id)}
				<div class="devicecard">
					<span class="deviceicon"><Cast size={15} /></span>
					<span class="devicetext">
						<strong>{receiver.name}</strong>
						<small>{receiver.id}</small>
					</span>
					<button
						class="outlined"
						type="button"
						onclick={() => unpair(receiver.id)}
						disabled={busy === receiver.id}
					>
						{busy === receiver.id ? 'Working…' : 'Unpair'}
					</button>
				</div>
			{/each}
		{/if}

		{#if cast?.receivers?.length}
			<h3 style="font-size:11px;letter-spacing:1px;text-transform:uppercase;color:var(--muted);margin-top:14px">
				Detected receivers
			</h3>
			{#each cast.receivers as receiver, index (receiver.id ?? index)}
				<div class="devicecard">
					<span class="deviceicon"><Cast size={15} /></span>
					<span class="devicetext">
						<strong>{receiverName(receiver)}</strong>
						<small>{receiver.model || receiver.id || 'Google Cast'}</small>
					</span>
					<button
						class="tonal"
						type="button"
						onclick={() => pair(receiver)}
						disabled={!receiver.id || busy === receiver.id}
					>
						{busy === receiver.id ? 'Pairing…' : 'Pair'}
					</button>
				</div>
			{/each}
		{:else if !discovering}
			<p class="muted" style="font-size:11px;margin-top:8px">
				No Cast receivers detected. Make sure the receiver is powered on and on the same network.
			</p>
		{/if}
	</section>
</div>

<style>
	.bridge-title { flex-wrap: wrap; }
	.bridge-add { margin-inline-start: auto; }
	.bridge-row { flex-wrap: wrap; }
	.bridge-row .devicetext { flex: 1 1 13rem; min-width: 0; }
	.bridge-row .devicetext strong,
	.bridge-row .devicetext small { white-space: normal; overflow-wrap: anywhere; }
	.bridge-form, .bridge-form label { display: grid; gap: 0.5rem; }
	.bridge-form { margin-block: 0.75rem; }
	.bridge-form h3 { margin: 0; }
	.bridge-form input { width: 100%; min-width: 0; }
	.bridge-actions { display: flex; flex-wrap: wrap; gap: 0.4rem; }
	.bridge-confirm { flex: 1 0 100%; overflow-wrap: anywhere; }
</style>
