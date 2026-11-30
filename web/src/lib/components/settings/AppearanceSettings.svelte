<script lang="ts">
	import {
		Download,
		FileJson,
		Image as ImageIcon,
		LayoutPanelLeft,
		Palette,
		RotateCcw,
		SlidersHorizontal,
		Sparkles,
		Upload,
		UserRound
	} from 'lucide-svelte';
	import { api } from '$lib/stores/api';
	import { appearanceStore } from '$lib/stores/appearance.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { downloadBlob } from '$lib/format';
	import Modal from '$lib/components/Modal.svelte';

	const presets = [
		{ value: '#b6a0ff', label: 'Hitori lavender' },
		{ value: '#7c6cf5', label: 'Namine indigo' },
		{ value: '#f2a6c6', label: 'Sakura' },
		{ value: '#8fd4a8', label: 'Sage' },
		{ value: '#f0c47a', label: 'Amber' }
	];

	type UploadKind = 'background' | 'banner' | 'logo' | 'favicon';

	let fileInput = $state<HTMLInputElement | null>(null);
	let importInput = $state<HTMLInputElement | null>(null);
	let uploadKind = $state<UploadKind>('background');
	let uploading = $state(false);
	let importing = $state(false);
	let resetOpen = $state(false);
	let resetting = $state(false);

	const appearance = $derived(appearanceStore.value);
	const opacity = $derived(appearance.uiOpacity);
	const blurDisabled = $derived(opacity >= 100);

	function update(patch: Parameters<typeof appearanceStore.update>[0]) {
		appearanceStore.update(patch);
	}

	function setAccent(value: string) {
		if (!/^#[0-9a-f]{6}$/i.test(value)) return;
		appearanceStore.update({ accentColor: value });
	}

	function pickImage(kind: UploadKind) {
		uploadKind = kind;
		fileInput?.click();
	}

	async function onFileChange(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		uploading = true;
		try {
			await appearanceStore.uploadImage(uploadKind, file);
			toast.success('Image uploaded');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not upload the image');
		} finally {
			uploading = false;
		}
	}

	async function resetImage(field: 'backgroundUrl' | 'bannerUrl' | 'logoUrl' | 'faviconUrl') {
		appearanceStore.removeImage(field);
		toast.push('Image reset to default');
	}

	async function exportTheme() {
		try {
			const data = await api.exportAppearance();
			downloadBlob('hitori-appearance.json', JSON.stringify(data, null, 2), 'application/json');
			toast.success('Theme JSON exported');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not export the theme');
		}
	}

	async function importTheme(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		importing = true;
		try {
			const text = await file.text();
			const json = JSON.parse(text) as unknown;
			await appearanceStore.importJson(json);
			toast.success('Theme imported');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not import this theme file');
		} finally {
			importing = false;
		}
	}

	async function resetAppearance() {
		resetting = true;
		try {
			await appearanceStore.reset();
			resetOpen = false;
			toast.success('Appearance reset to defaults');
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not reset appearance');
		} finally {
			resetting = false;
		}
	}
</script>

<input
	bind:this={fileInput}
	type="file"
	accept="image/png,image/jpeg,image/webp,image/gif,image/x-icon"
	hidden
	onchange={onFileChange}
/>
<input bind:this={importInput} type="file" accept="application/json,.json" hidden onchange={importTheme} />

<div class="settingsgrid">
	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><Palette size={17} /></span>
			<div>
				<h2>Color &amp; mode</h2>
				<p>A single seed drives the full Material 3 tonal palette.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Theme mode</strong>
				<small>Follow the system or force a dark or light palette.</small>
			</div>
			<div class="settingcontrol">
				<div class="segmented" role="group" aria-label="Theme mode">
					<button
						class:active={appearance.theme === 'dark'}
						type="button"
						onclick={() => update({ theme: 'dark' })}
					>
						Dark
					</button>
					<button
						class:active={appearance.theme === 'light'}
						type="button"
						onclick={() => update({ theme: 'light' })}
					>
						Light
					</button>
					<button
						class:active={appearance.theme === 'system'}
						type="button"
						onclick={() => update({ theme: 'system' })}
					>
						System
					</button>
				</div>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Accent seed color</strong>
				<small>The base hue for primary, containers, surfaces, and status tints.</small>
			</div>
			<div class="settingcontrol">
				<div class="colorrow">
					<input
						type="color"
						value={appearance.accentColor}
						oninput={(event) => setAccent(event.currentTarget.value)}
						aria-label="Accent color picker"
					/>
					<input
						type="text"
						value={appearance.accentColor}
						oninput={(event) => setAccent(event.currentTarget.value)}
						onblur={(event) => {
							if (!/^#[0-9a-f]{6}$/i.test(event.currentTarget.value))
								event.currentTarget.value = appearance.accentColor;
						}}
						spellcheck="false"
						aria-label="Accent hex value"
					/>
				</div>
			</div>
		</div>

		<div class="swatches" style="padding:4px 0 6px 0" role="group" aria-label="Preset accent colors">
			{#each presets as preset (preset.value)}
				<button
					class="swatch"
					class:active={appearance.accentColor.toLowerCase() === preset.value}
					type="button"
					style="background:{preset.value}"
					title={preset.label}
					aria-label={preset.label}
					onclick={() => update({ accentColor: preset.value })}
				></button>
			{/each}
		</div>
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><SlidersHorizontal size={17} /></span>
			<div>
				<h2>Transparency &amp; glass</h2>
				<p>Changes preview live and save automatically.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>UI surface opacity</strong>
				<small>How much of the wallpaper shows through panels and the sidebar.</small>
			</div>
			<div class="settingcontrol">
				<input
					type="range"
					min="40"
					max="100"
					step="1"
					value={appearance.uiOpacity}
					oninput={(event) => update({ uiOpacity: Number(event.currentTarget.value) })}
					style="--fill:{((appearance.uiOpacity - 40) / 60) * 100}%"
					aria-label="UI surface opacity"
				/>
				<output>{appearance.uiOpacity}%</output>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Glass backdrop blur</strong>
				<small>
					{#if blurDisabled}
						Set surface opacity below 100% to enable the glass effect.
					{:else}
						Blur strength on translucent surfaces.
					{/if}
				</small>
			</div>
			<div class="settingcontrol">
				<input
					type="range"
					min="0"
					max="40"
					step="1"
					value={appearance.glassBlur}
					disabled={blurDisabled}
					oninput={(event) => update({ glassBlur: Number(event.currentTarget.value) })}
					style="--fill:{(appearance.glassBlur / 40) * 100}%"
					aria-label="Glass backdrop blur"
				/>
				<output>{appearance.glassBlur}px</output>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Background dim</strong>
				<small>A dark scrim over the wallpaper for legibility.</small>
			</div>
			<div class="settingcontrol">
				<input
					type="range"
					min="0"
					max="85"
					step="1"
					value={appearance.backgroundDim}
					oninput={(event) => update({ backgroundDim: Number(event.currentTarget.value) })}
					style="--fill:{(appearance.backgroundDim / 85) * 100}%"
					aria-label="Background dim"
				/>
				<output>{appearance.backgroundDim}%</output>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Now Playing bar opacity</strong>
				<small>Opacity of the artwork backdrop behind the top bar.</small>
			</div>
			<div class="settingcontrol">
				<input
					type="range"
					min="40"
					max="100"
					step="1"
					value={appearance.nowPlayingOpacity}
					oninput={(event) => update({ nowPlayingOpacity: Number(event.currentTarget.value) })}
					style="--fill:{((appearance.nowPlayingOpacity - 40) / 60) * 100}%"
					aria-label="Now Playing bar opacity"
				/>
				<output>{appearance.nowPlayingOpacity}%</output>
			</div>
		</div>
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><LayoutPanelLeft size={17} /></span>
			<div>
				<h2>Layout</h2>
				<p>Where the sidebar lives and how the library opens.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Sidebar position</strong>
				<small>Move the navigation rail to the right edge.</small>
			</div>
			<div class="settingcontrol">
				<div class="segmented" role="group" aria-label="Sidebar position">
					<button
						class:active={appearance.sidebarSide === 'left'}
						type="button"
						onclick={() => update({ sidebarSide: 'left' })}
					>
						Left
					</button>
					<button
						class:active={appearance.sidebarSide === 'right'}
						type="button"
						onclick={() => update({ sidebarSide: 'right' })}
					>
						Right
					</button>
				</div>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Default sidebar state</strong>
				<small>Expanded rail with labels, or a compact 72px icon rail.</small>
			</div>
			<div class="settingcontrol">
				<div class="segmented" role="group" aria-label="Default sidebar state">
					<button
						class:active={!appearance.sidebarCollapsed}
						type="button"
						onclick={() => update({ sidebarCollapsed: false })}
					>
						Expanded
					</button>
					<button
						class:active={appearance.sidebarCollapsed}
						type="button"
						onclick={() => update({ sidebarCollapsed: true })}
					>
						Collapsed
					</button>
				</div>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Default library view</strong>
				<small>Used when you open the Albums, Artists, or Tracks tab.</small>
			</div>
			<div class="settingcontrol">
				<div class="segmented" role="group" aria-label="Default library view">
					<button
						class:active={appearance.defaultView === 'grid'}
						type="button"
						onclick={() => update({ defaultView: 'grid' })}
					>
						Grid
					</button>
					<button
						class:active={appearance.defaultView === 'list'}
						type="button"
						onclick={() => update({ defaultView: 'list' })}
					>
						List
					</button>
				</div>
			</div>
		</div>
	</section>

	<section class="settingscard">
		<div class="settingscardtitle">
			<span class="tinticon"><UserRound size={17} /></span>
			<div>
				<h2>Identity</h2>
				<p>Names shown in the sidebar, browser tab, and hero.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>App name</strong>
				<small>Updates the sidebar title and the browser tab.</small>
			</div>
			<div class="settingcontrol">
				<input
					type="text"
					value={appearance.siteName}
					maxlength="120"
					oninput={(event) => update({ siteName: event.currentTarget.value })}
					aria-label="App name"
				/>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Tagline</strong>
				<small>Small line under the brand name in the sidebar.</small>
			</div>
			<div class="settingcontrol">
				<input
					type="text"
					value={appearance.tagline}
					maxlength="200"
					placeholder="Self-hosted music"
					oninput={(event) => update({ tagline: event.currentTarget.value })}
					aria-label="Tagline"
				/>
			</div>
		</div>
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><Sparkles size={17} /></span>
			<div>
				<h2>Custom artwork</h2>
				<p>PNG, JPEG, WebP, GIF, or ICO up to 10 MiB. Changes preview instantly.</p>
			</div>
		</div>

		<div class="uploadrow">
			{#if appearance.backgroundUrl}
				<img class="appearancepreview" src={appearance.backgroundUrl} alt="Wallpaper preview" />
			{:else}
				<span class="appearancepreview" style="display:grid;place-items:center;color:var(--muted)">
					<ImageIcon size={18} />
				</span>
			{/if}
			<div class="uploadtext">
				<strong>Background wallpaper</strong>
				<small>Fixed full-window image behind the translucent shell.</small>
			</div>
			<div class="actions">
				<button class="tonal" type="button" onclick={() => pickImage('background')} disabled={uploading}>
					<Upload size={13} /> Upload
				</button>
				<button
					class="outlined"
					type="button"
					onclick={() => resetImage('backgroundUrl')}
					disabled={!appearance.backgroundUrl}
				>
					Reset
				</button>
			</div>
		</div>

		<div class="uploadrow">
			{#if appearance.bannerUrl}
				<img class="appearancepreview" src={appearance.bannerUrl} alt="Banner preview" />
			{:else}
				<span class="appearancepreview" style="display:grid;place-items:center;color:var(--muted)">
					<ImageIcon size={18} />
				</span>
			{/if}
			<div class="uploadtext">
				<strong>Overview banner</strong>
				<small>Replaces the featured album art on the Overview hero.</small>
			</div>
			<div class="actions">
				<button class="tonal" type="button" onclick={() => pickImage('banner')} disabled={uploading}>
					<Upload size={13} /> Upload
				</button>
				<button
					class="outlined"
					type="button"
					onclick={() => resetImage('bannerUrl')}
					disabled={!appearance.bannerUrl}
				>
					Reset
				</button>
			</div>
		</div>

		<div class="uploadrow">
			<img
				class="appearancepreview logo"
				src={appearance.logoUrl || '/logo.svg'}
				alt="Logo preview"
			/>
			<div class="uploadtext">
				<strong>Custom logo</strong>
				<small>Shown at 36×36 in the sidebar; defaults to /logo.svg.</small>
			</div>
			<div class="actions">
				<button class="tonal" type="button" onclick={() => pickImage('logo')} disabled={uploading}>
					<Upload size={13} /> Upload
				</button>
				<button
					class="outlined"
					type="button"
					onclick={() => resetImage('logoUrl')}
					disabled={!appearance.logoUrl}
				>
					Reset
				</button>
			</div>
		</div>

		<div class="uploadrow">
			<img
				class="appearancepreview logo"
				src={appearance.faviconUrl || '/favicon.svg'}
				alt="Favicon preview"
			/>
			<div class="uploadtext">
				<strong>Custom favicon</strong>
				<small>The browser tab icon; defaults to /favicon.svg.</small>
			</div>
			<div class="actions">
				<button class="tonal" type="button" onclick={() => pickImage('favicon')} disabled={uploading}>
					<Upload size={13} /> Upload
				</button>
				<button
					class="outlined"
					type="button"
					onclick={() => resetImage('faviconUrl')}
					disabled={!appearance.faviconUrl}
				>
					Reset
				</button>
			</div>
		</div>
	</section>

	<section class="settingscard full">
		<div class="settingscardtitle">
			<span class="tinticon"><FileJson size={17} /></span>
			<div>
				<h2>Theme portability</h2>
				<p>Move your look between Hitori instances.</p>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Export theme JSON</strong>
				<small>Downloads the seed, mode, glass sliders, layout, and identity settings.</small>
			</div>
			<div class="settingcontrol">
				<button class="outlined" type="button" onclick={exportTheme}>
					<Download size={14} /> Export JSON
				</button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Import theme JSON</strong>
				<small>Validates the schema and applies the theme immediately.</small>
			</div>
			<div class="settingcontrol">
				<button class="outlined" type="button" onclick={() => importInput?.click()} disabled={importing}>
					<Upload size={14} /> {importing ? 'Importing…' : 'Import JSON'}
				</button>
			</div>
		</div>

		<div class="settingrow">
			<div class="settingtext">
				<strong>Reset appearance</strong>
				<small>Restore the default lavender palette, glass values, and artwork.</small>
			</div>
			<div class="settingcontrol">
				<button class="outlined" type="button" onclick={() => (resetOpen = true)}>
					<RotateCcw size={14} /> Reset defaults
				</button>
			</div>
		</div>
	</section>
</div>

<Modal open={resetOpen} title="Reset appearance" onclose={() => (resetOpen = false)} narrow>
	<div class="modalbody">
		<p style="font-size:12px;color:var(--muted)">
			Reset every appearance setting to the Hitori defaults? Your library, playlists, and statistics
			are not affected.
		</p>
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={() => (resetOpen = false)}>Cancel</button>
			<button class="filled" type="button" onclick={resetAppearance} disabled={resetting}>
				<RotateCcw size={14} /> {resetting ? 'Resetting…' : 'Reset appearance'}
			</button>
		</div>
	</div>
</Modal>
