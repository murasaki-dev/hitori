<script lang="ts">
	import { onMount } from 'svelte';
	import {
		AlertTriangle,
		Compass,
		Copy,
		ImagePlus,
		Link2,
		ListPlus,
		Loader2,
		Pause,
		Pencil,
		Play,
		Plus,
		Radio as RadioIcon,
		RefreshCw,
		Square,
		Trash2,
		Volume2
	} from 'lucide-svelte';
	import { radioStore } from '$lib/stores/radio.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { api, type RadioStation } from '$lib/stores/api';
	import Modal from '$lib/components/Modal.svelte';

	let url = $state('');
	let name = $state('');
	let genre = $state('');
	let adding = $state(false);
	let importing = $state(false);
	let formError = $state('');
	let urlInput = $state<HTMLInputElement | null>(null);

	let editing = $state<RadioStation | null>(null);
	let editName = $state('');
	let editGenre = $state('');
	let savingEdit = $state(false);
	let editError = $state('');
	let editLogoUrl = $state<string | null>(null);
	let editLogoError = $state('');
	let uploadingEditLogo = $state(false);
	let editLogoInput = $state<HTMLInputElement | null>(null);

	const liveLine = $derived(radioStore.nowPlaying);
	const discoverQuery = $derived(radioStore.nowPlaying.trim());

	onMount(() => {
		void radioStore.load();
	});

	function messageOf(error: unknown, fallback: string) {
		return error instanceof Error && error.message ? error.message : fallback;
	}

	function validUrl(value: string): boolean {
		return /^https?:\/\/\S+$/i.test(value);
	}

	async function addStation(event: SubmitEvent) {
		event.preventDefault();
		formError = '';
		const trimmed = url.trim();
		if (!validUrl(trimmed)) {
			formError = 'Enter a full stream URL starting with http:// or https://.';
			return;
		}
		adding = true;
		try {
			const station = await radioStore.addStation({
				url: trimmed,
				name: name.trim() || undefined,
				genre: genre.trim() || undefined
			});
			toast.success(`Added “${station.name}”`);
			url = '';
			name = '';
			genre = '';
		} catch (error) {
			formError = messageOf(error, 'Could not add this station');
			toast.error(formError);
		} finally {
			adding = false;
		}
	}

	async function importPlaylist() {
		formError = '';
		const trimmed = url.trim();
		if (!trimmed) {
			formError = 'Paste a stream or playlist URL first.';
			urlInput?.focus();
			return;
		}
		if (!validUrl(trimmed)) {
			formError = 'Enter a full URL starting with http:// or https://.';
			return;
		}
		importing = true;
		try {
			const result = await radioStore.importPlaylist(trimmed);
			if (result.imported > 0) {
				const skipped = result.skipped
					? ` · skipped ${result.skipped} duplicate${result.skipped === 1 ? '' : 's'}`
					: '';
				toast.success(
					`Imported ${result.imported} station${result.imported === 1 ? '' : 's'}${skipped}`
				);
				url = '';
				name = '';
				genre = '';
			} else {
				toast.push('No new stations were found in that playlist.');
			}
		} catch (error) {
			formError = messageOf(error, 'Could not import this playlist');
			toast.error(formError);
		} finally {
			importing = false;
		}
	}

	function stationActive(station: RadioStation) {
		return radioStore.current?.id === station.id;
	}

	function stationPlaying(station: RadioStation) {
		return stationActive(station) && radioStore.playing;
	}

	function toggleStation(station: RadioStation) {
		if (stationActive(station)) void radioStore.toggle();
		else void radioStore.play(station);
	}

	function openEdit(station: RadioStation) {
		editing = station;
		editName = station.name;
		editGenre = station.genre ?? '';
		editLogoUrl = station.logoUrl ?? null;
		editLogoError = '';
		uploadingEditLogo = false;
		editError = '';
	}

	function closeEdit() {
		editing = null;
		savingEdit = false;
		uploadingEditLogo = false;
		editLogoUrl = null;
		editLogoError = '';
		editError = '';
	}

	async function uploadEditLogo(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		uploadingEditLogo = true;
		editLogoError = '';
		try {
			const upload = await api.upload('radio', file);
			editLogoUrl = upload.url;
		} catch (error) {
			editLogoError = messageOf(error, 'Could not upload that image');
		} finally {
			uploadingEditLogo = false;
		}
	}

	function removeEditLogo() {
		editLogoUrl = null;
		editLogoError = '';
	}

	async function saveEdit(event: SubmitEvent) {
		event.preventDefault();
		if (!editing) return;
		if (!editName.trim()) {
			editError = 'A station name is required.';
			return;
		}
		savingEdit = true;
		editError = '';
		try {
			await radioStore.renameStation(editing.id, editName, editGenre, editLogoUrl);
			toast.success('Station updated');
			closeEdit();
		} catch (error) {
			editError = messageOf(error, 'Could not update this station');
		} finally {
			savingEdit = false;
		}
	}

	async function removeStation(station: RadioStation) {
		if (!confirm(`Delete “${station.name}”?`)) return;
		try {
			await radioStore.removeStation(station.id);
			toast.success('Station removed');
		} catch (error) {
			toast.error(messageOf(error, 'Could not delete this station'));
		}
	}

	async function copyStreamUrl(station: RadioStation) {
		try {
			await navigator.clipboard.writeText(station.url);
			toast.success('Stream URL copied');
		} catch {
			toast.error('Could not copy the stream URL');
		}
	}
</script>

<div class="pagetitle radiohead">
	<div>
		<div class="eyebrow">STREAMS</div>
		<h1>Radio</h1>
		<p>
			Bookmark internet radio stations and listen live. Add a direct stream, or import a hosted
			M3U/PLS playlist in one go.
		</p>
	</div>
	{#if radioStore.playing}
		<span class="badge accent onairbadge">
			<span class="livepulse" aria-hidden="true"></span>
			On air
		</span>
	{/if}
</div>

<section class="panel radioadd" aria-label="Add a radio station">
	<form onsubmit={addStation}>
		<div class="radioaddgrid">
			<label class="span2">
				Stream or playlist URL
				<input
					bind:this={urlInput}
					bind:value={url}
					type="url"
					inputmode="url"
					autocomplete="off"
					spellcheck="false"
					placeholder="https://stream.example.com/live.mp3"
					required
				/>
			</label>
			<label>
				Name <small>(optional)</small>
				<input bind:value={name} maxlength="120" placeholder="Night Drive FM" />
			</label>
			<label>
				Genre <small>(optional)</small>
				<input bind:value={genre} maxlength="80" placeholder="Synthwave" />
			</label>
		</div>
		<div class="radioaddactions">
			<button class="filled" type="submit" disabled={adding || importing}>
				{#if adding}<Loader2 size={14} class="spin" />{:else}<Plus size={14} />{/if}
				{adding ? 'Adding…' : 'Add station'}
			</button>
			<button
				class="tonal"
				type="button"
				onclick={importPlaylist}
				disabled={adding || importing}
				title="Fetch a hosted M3U or PLS playlist and bookmark every stream"
			>
				{#if importing}<Loader2 size={14} class="spin" />{:else}<ListPlus size={14} />{/if}
				{importing ? 'Importing…' : 'Import M3U/PLS'}
			</button>
			<p class="muted radiohint">
				Use a direct MP3/AAC stream URL or a hosted M3U/PLS playlist · up to 200 entries.
			</p>
		</div>
		{#if formError}
			<p class="formerror" role="alert">{formError}</p>
		{/if}
	</form>
</section>

{#if radioStore.current}
	{@const current = radioStore.current}
	<section class="panel radioplayer" class:onair={radioStore.playing} aria-label="Current radio station">
		<div class="radioart" class:playing={radioStore.playing}>
			{#if radioStore.artworkUrl}
				<img src={radioStore.artworkUrl} alt="" loading="lazy" />
			{:else}
				<RadioIcon size={26} />
			{/if}
		</div>
		<div class="radioinfo">
			<div class="radioeyebrow">
				<span class="eyebrow">{radioStore.playing ? 'ON AIR' : 'PAUSED'}</span>
				{#if current.genre}<span class="pill">{current.genre}</span>{/if}
			</div>
			<h2>{current.name}</h2>
			<p class="radionowline" aria-live="polite">
				{#if radioStore.metadataLoading && !radioStore.hasMetadata}
					<Loader2 size={12} class="spin" /> Tuning in…
				{:else if radioStore.hasMetadata}
					{liveLine}
				{:else}
					{current.name}
				{/if}
			</p>
			{#if radioStore.discoveredMeta?.album}
				<p class="radioalbum">{radioStore.discoveredMeta.album}</p>
			{/if}
			{#if radioStore.playError}
				<p class="formerror" role="alert">{radioStore.playError}</p>
			{/if}
		</div>
		<div class="radiocontrols">
			<button
				class="playbtn radiomainplay"
				type="button"
				onclick={() => radioStore.toggle()}
				aria-label={radioStore.playing ? `Pause ${current.name}` : `Play ${current.name}`}
				title={radioStore.playing ? 'Pause' : 'Play'}
			>
				{#if radioStore.playing}<Pause size={16} />{:else}<Play size={16} />{/if}
			</button>
			<label class="volumewrap" title="Radio volume">
				<Volume2 size={15} />
				<input
					type="range"
					min="0"
					max="1"
					step="0.01"
					value={radioStore.volume}
					style="--fill:{Math.round(radioStore.volume * 100)}%"
					oninput={(event) => radioStore.setVolume(Number(event.currentTarget.value))}
					aria-label="Radio volume"
				/>
			</label>
			{#if discoverQuery}
				<a
					class="tonal discoverlink"
					href={`/discover?q=${encodeURIComponent(discoverQuery)}`}
					title="Search Discover for this artist and track"
				>
					<Compass size={14} /> Find on Discover
				</a>
			{/if}
			<button class="textbtn" type="button" onclick={() => radioStore.stop()} title="Stop radio">
				<Square size={12} /> Stop
			</button>
		</div>
	</section>
{/if}

{#if radioStore.loading && !radioStore.stations.length}
	<div class="loadingline"><Loader2 size={14} class="spin" /> Loading radio stations…</div>
{:else if radioStore.error && !radioStore.stations.length}
	<div class="notice" role="alert">
		<AlertTriangle size={15} />
		<span>{radioStore.error}</span>
		<button class="textbtn" type="button" onclick={() => void radioStore.load()}>
			<RefreshCw size={12} /> Retry
		</button>
	</div>
{:else if !radioStore.stations.length}
	<div class="emptystate radioempty">
		<RadioIcon size={26} />
		<strong>No stations bookmarked yet</strong>
		<span>
			Paste a direct MP3/AAC stream or a hosted M3U/PLS playlist above. Importing a playlist can
			add up to 200 stations at once.
		</span>
		<button class="tonal" type="button" onclick={() => urlInput?.focus()}>
			<Link2 size={14} /> Add your first station
		</button>
	</div>
{:else}
	{#if radioStore.error}
		<div class="notice" role="alert" style="margin-bottom:12px">
			<AlertTriangle size={15} />
			<span>{radioStore.error}</span>
			<button class="textbtn" type="button" onclick={() => void radioStore.load()}>
				<RefreshCw size={12} /> Retry
			</button>
		</div>
	{/if}

	<div class="radiogrid" role="list">
		{#each radioStore.stations as station (station.id)}
			<article class="radiocard" class:active={stationActive(station)} role="listitem">
				<div class="radiocardtop">
					<div class="stationlogo">
						{#if station.logoUrl}
							<img src={station.logoUrl} alt="" loading="lazy" />
						{:else}
							<RadioIcon size={18} />
						{/if}
					</div>
					<div class="stationinfo">
						<strong title={station.name}>{station.name}</strong>
						<span class="radiogenre">{station.genre || 'Internet radio'}</span>
						{#if stationActive(station)}
							<span class="radionow" class:live={radioStore.playing}>
								{#if radioStore.metadataLoading && !radioStore.hasMetadata}
									<Loader2 size={11} class="spin" /> Tuning in…
								{:else if radioStore.hasMetadata}
									{liveLine}
								{:else}
									{station.name}
								{/if}
							</span>
						{/if}
					</div>
					<button
						class="stationplay"
						class:playing={stationPlaying(station)}
						type="button"
						onclick={() => toggleStation(station)}
						aria-label={stationPlaying(station) ? `Pause ${station.name}` : `Play ${station.name}`}
						title={stationPlaying(station) ? 'Pause' : 'Play'}
					>
						{#if stationPlaying(station)}<Pause size={15} />{:else}<Play size={15} />{/if}
					</button>
				</div>
				<div class="radiocardbottom">
					<span class="radiocount">
						{station.playCount > 0
							? `${station.playCount} play${station.playCount === 1 ? '' : 's'}`
							: 'Not played yet'}
					</span>
					<div class="stationactions">
						<button
							class="iconbtn"
							type="button"
							onclick={() => openEdit(station)}
							aria-label={`Edit ${station.name}`}
							title="Edit name and genre"
						>
							<Pencil size={14} />
						</button>
						<button
							class="iconbtn"
							type="button"
							onclick={() => copyStreamUrl(station)}
							aria-label={`Copy stream URL for ${station.name}`}
							title="Copy stream URL"
						>
							<Copy size={14} />
						</button>
						<button
							class="iconbtn stationdelete"
							type="button"
							onclick={() => removeStation(station)}
							aria-label={`Delete ${station.name}`}
							title="Delete station"
						>
							<Trash2 size={14} />
						</button>
					</div>
				</div>
			</article>
		{/each}
	</div>
{/if}

<Modal open={editing !== null} title="Edit station" onclose={closeEdit} narrow>
	<form class="modalbody" onsubmit={saveEdit}>
		<div class="iconfield">
			<div class="editlogo" class:empty={!editLogoUrl}>
				{#if editLogoUrl}
					<img src={editLogoUrl} alt="Station icon preview" />
				{:else}
					<RadioIcon size={20} />
				{/if}
			</div>
			<div class="iconmeta">
				<span class="iconlabel">Station icon</span>
				<div class="iconactions">
					<button
						class="tonal iconupload"
						type="button"
						onclick={() => editLogoInput?.click()}
						disabled={uploadingEditLogo}
					>
						{#if uploadingEditLogo}
							<Loader2 size={13} class="spin" /> Uploading…
						{:else}
							<ImagePlus size={13} /> Upload image
						{/if}
					</button>
					{#if editLogoUrl}
						<button
							class="textbtn"
							type="button"
							onclick={removeEditLogo}
							disabled={uploadingEditLogo}
						>
							Remove icon
						</button>
					{/if}
					<input
						bind:this={editLogoInput}
						type="file"
						accept="image/png,image/jpeg,image/webp,image/gif,image/x-icon"
						hidden
						onchange={uploadEditLogo}
					/>
				</div>
				<p class="iconhint muted">PNG, JPEG, WebP, GIF or ICO.</p>
				{#if editLogoError}<p class="formerror" role="alert">{editLogoError}</p>{/if}
			</div>
		</div>
		<div class="modalfields">
			<label>
				Station name
				<input bind:value={editName} required maxlength="120" placeholder="Night Drive FM" />
			</label>
			<label>
				Genre <small>(optional)</small>
				<input bind:value={editGenre} maxlength="80" placeholder="Synthwave" />
			</label>
		</div>
		{#if editError}<p class="formerror" role="alert">{editError}</p>{/if}
		<div class="modalfoot">
			<button class="outlined" type="button" onclick={closeEdit}>Cancel</button>
			<button class="filled" disabled={savingEdit}>
				{#if savingEdit}<Loader2 size={13} class="spin" />{/if}
				{savingEdit ? 'Saving…' : 'Save changes'}
			</button>
		</div>
	</form>
</Modal>

<style>
	.radiohead {
		display: flex;
		align-items: flex-end;
		justify-content: space-between;
		gap: 14px;
		flex-wrap: wrap;
	}

	.radiohead .eyebrow {
		margin-bottom: 3px;
	}

	.onairbadge {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		margin-bottom: 4px;
		padding: 4px 9px;
		color: var(--ok);
		background: color-mix(in srgb, var(--ok) 14%, transparent);
	}

	.livepulse {
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: var(--ok);
		animation: radiopulse 1.6s ease-in-out infinite;
	}

	.radioadd {
		margin-bottom: 14px;
	}

	.radioaddgrid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 10px 12px;
	}

	.radioaddgrid .span2 {
		grid-column: 1 / -1;
	}

	.radioaddactions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px 10px;
		margin-top: 12px;
	}

	.radiohint {
		flex-basis: 100%;
		margin: 0;
		font-size: 10px;
		line-height: 1.45;
	}

	.radioplayer {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: 14px;
		margin-bottom: 16px;
		background: color-mix(in srgb, var(--accent) 5%, var(--surface));
		border-color: color-mix(in srgb, var(--accent) 24%, var(--line));
	}

	.radioplayer.onair {
		border-color: color-mix(in srgb, var(--ok) 34%, var(--line));
	}

	.radioart {
		position: relative;
		display: grid;
		place-items: center;
		width: 66px;
		height: 66px;
		border-radius: 16px;
		overflow: hidden;
		background: color-mix(in srgb, var(--accent) 14%, transparent);
		color: var(--accent);
		flex: none;
	}

	.radioart img {
		width: 100%;
		height: 100%;
		object-fit: cover;
	}

	.radioart.playing::after {
		content: '';
		position: absolute;
		inset: 0;
		border-radius: inherit;
		border: 1px solid color-mix(in srgb, var(--ok) 42%, transparent);
		box-shadow: inset 0 0 18px color-mix(in srgb, var(--ok) 18%, transparent);
	}

	.radioinfo {
		min-width: 0;
	}

	.radioeyebrow {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-bottom: 2px;
	}

	.radioeyebrow .eyebrow {
		margin: 0;
	}

	.radioinfo h2 {
		margin: 0 0 2px;
		font-size: 20px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radionowline {
		display: flex;
		align-items: center;
		gap: 6px;
		margin: 0;
		min-height: 18px;
		color: var(--muted);
		font-size: 12px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radioalbum {
		margin: 1px 0 0;
		color: var(--muted);
		font-size: 10.5px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radiocontrols {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		flex-wrap: wrap;
		gap: 8px 10px;
	}

	.radiomainplay {
		width: 42px;
		height: 42px;
	}

	.volumewrap {
		display: flex;
		align-items: center;
		flex-direction: row;
		gap: 7px;
		width: 132px;
		color: var(--muted);
	}

	.volumewrap input {
		flex: 1;
		min-width: 0;
	}

	.discoverlink {
		white-space: nowrap;
	}

	.radiogrid {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(270px, 1fr));
		gap: 10px;
	}

	.radiocard {
		display: flex;
		flex-direction: column;
		gap: 8px;
		padding: 12px;
		border-radius: 13px;
		border: 1px solid var(--line);
		background: var(--surface);
		min-width: 0;
		transition:
			border-color 0.15s ease,
			background-color 0.15s ease;
	}

	.radiocard:hover {
		border-color: var(--line-strong);
	}

	.radiocard.active {
		border-color: color-mix(in srgb, var(--accent) 38%, var(--line));
		background: color-mix(in srgb, var(--accent) 5%, var(--surface));
	}

	.radiocardtop {
		display: flex;
		align-items: center;
		gap: 10px;
		min-width: 0;
	}

	.stationlogo {
		display: grid;
		place-items: center;
		width: 42px;
		height: 42px;
		border-radius: 11px;
		overflow: hidden;
		background: color-mix(in srgb, var(--accent) 12%, transparent);
		color: var(--accent);
		flex: none;
	}

	.stationlogo img {
		width: 100%;
		height: 100%;
		object-fit: cover;
	}

	.stationinfo {
		display: flex;
		flex-direction: column;
		gap: 1px;
		min-width: 0;
		flex: 1;
	}

	.stationinfo strong {
		font-size: 13px;
		font-weight: 600;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radiogenre {
		color: var(--muted);
		font-size: 10px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radionow {
		display: flex;
		align-items: center;
		gap: 5px;
		margin-top: 2px;
		color: var(--accent);
		font-size: 10.5px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.radionow.live {
		color: var(--ok);
	}

	.stationplay {
		display: inline-grid;
		place-items: center;
		width: 34px;
		height: 34px;
		border-radius: 50%;
		background: color-mix(in srgb, var(--accent) 14%, transparent);
		color: var(--accent);
		flex: none;
	}

	.stationplay:hover {
		background: color-mix(in srgb, var(--accent) 24%, transparent);
	}

	.stationplay.playing {
		background: color-mix(in srgb, var(--ok) 16%, transparent);
		color: var(--ok);
	}

	.radiocardbottom {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding-top: 7px;
		border-top: 1px solid var(--line);
	}

	.radiocount {
		color: var(--muted);
		font-size: 9.5px;
		letter-spacing: 0.2px;
	}

	.stationactions {
		display: flex;
		align-items: center;
		gap: 1px;
	}

	.stationactions .iconbtn {
		width: 28px;
		height: 28px;
	}

	.stationdelete:hover {
		color: var(--danger);
		background: color-mix(in srgb, var(--danger) 10%, transparent);
	}

	.radioempty {
		gap: 9px;
	}

	.iconfield {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 10px;
		border: 1px solid var(--line);
		border-radius: 12px;
		background: color-mix(in srgb, var(--text) 3%, transparent);
	}

	.editlogo {
		display: grid;
		place-items: center;
		width: 56px;
		height: 56px;
		flex: none;
		border-radius: 13px;
		overflow: hidden;
		background: color-mix(in srgb, var(--accent) 12%, transparent);
		color: var(--accent);
	}

	.editlogo.empty {
		border: 1px dashed color-mix(in srgb, var(--accent) 30%, var(--line));
	}

	.editlogo img {
		width: 100%;
		height: 100%;
		object-fit: cover;
	}

	.iconmeta {
		display: flex;
		flex-direction: column;
		gap: 4px;
		min-width: 0;
	}

	.iconlabel {
		font-size: 11px;
		font-weight: 600;
	}

	.iconactions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px 6px;
	}

	.iconupload {
		padding: 6px 12px;
		font-size: 11px;
	}

	.iconhint {
		margin: 0;
		font-size: 9.5px;
		line-height: 1.4;
	}

	@media (max-width: 900px) {
		.radioplayer {
			grid-template-columns: auto minmax(0, 1fr);
		}

		.radiocontrols {
			grid-column: 1 / -1;
			justify-content: flex-start;
		}

		.volumewrap {
			width: 120px;
		}
	}

	@media (max-width: 620px) {
		.radioaddgrid {
			grid-template-columns: minmax(0, 1fr);
		}

		.radioaddgrid .span2 {
			grid-column: auto;
		}

		.radioart {
			width: 52px;
			height: 52px;
			border-radius: 13px;
		}

		.radioinfo h2 {
			font-size: 17px;
		}

		.volumewrap {
			flex: 1;
			width: auto;
		}
	}

	@keyframes radiopulse {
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
