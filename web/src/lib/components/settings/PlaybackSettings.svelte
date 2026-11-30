<script lang="ts">
	import { onMount } from 'svelte';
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
	import { api, type CastDiscover, type Device } from '$lib/stores/api';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { timeAgo } from '$lib/format';

	let cast = $state<CastDiscover | null>(null);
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
	});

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
