<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/stores';
	import { Database, Monitor, Palette, SlidersHorizontal } from 'lucide-svelte';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import GeneralSettings from '$lib/components/settings/GeneralSettings.svelte';
	import PlaybackSettings from '$lib/components/settings/PlaybackSettings.svelte';
	import AppearanceSettings from '$lib/components/settings/AppearanceSettings.svelte';
	import DataSettings from '$lib/components/settings/DataSettings.svelte';

	const validTabs = ['general', 'playback', 'appearance', 'data'] as const;
	type Tab = (typeof validTabs)[number];

	const rawTab = $derived($page.url.searchParams.get('tab'));
	const activeTab = $derived<Tab>(
		validTabs.includes(rawTab as Tab) ? (rawTab as Tab) : 'general'
	);

	const tabs = [
		{ id: 'general', label: 'General & Library', icon: SlidersHorizontal },
		{ id: 'playback', label: 'Playback & Devices', icon: Monitor },
		{ id: 'appearance', label: 'Appearance & Identity', icon: Palette },
		{ id: 'data', label: 'Data', icon: Database }
	] as const;

	const saveError = $derived(
		appearanceStore.saveState === 'error' ||
			Boolean(appearanceStore.lastError) ||
			Boolean(settingsStore.loaded && settingsStore.error)
	);
	const saveBusy = $derived(appearanceStore.saveState === 'saving' || settingsStore.saving);
	const saveLabel = $derived(saveError ? 'Error saving' : saveBusy ? 'Saving…' : 'Saved');

	function selectTab(tab: Tab) {
		if (tab === activeTab) return;
		void goto(`/settings?tab=${tab}`, { replaceState: true, noScroll: true, keepFocus: true });
	}
</script>

<div class="settingsmasthead">
	<div>
		<span class="eyebrow">CONTROL ROOM</span>
		<h1>Settings</h1>
		<p class="muted" style="font-size:12px;margin:0">
			Library, playback, appearance, and data — all in one quiet place.
		</p>
	</div>
	<span class="savestate" aria-live="polite">
		<span
			class="statusdot"
			class:warn={saveBusy && !saveError}
			class:danger={saveError}
		></span>
		{saveLabel}
	</span>
</div>

<div class="settingsnav" role="tablist" aria-label="Settings sections">
	{#each tabs as tab (tab.id)}
		<button
			class:active={activeTab === tab.id}
			type="button"
			role="tab"
			aria-selected={activeTab === tab.id}
			onclick={() => selectTab(tab.id)}
		>
			<tab.icon size={14} />
			{tab.label}
		</button>
	{/each}
</div>

{#if activeTab === 'general'}
	<GeneralSettings />
{:else if activeTab === 'playback'}
	<PlaybackSettings />
{:else if activeTab === 'appearance'}
	<AppearanceSettings />
{:else}
	<DataSettings />
{/if}
