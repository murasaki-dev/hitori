<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import {
		AlertTriangle,
		Camera,
		Link2,
		Loader2,
		Lock,
		MoveRight,
		Save,
		Sparkles,
		Trash2,
		X
	} from 'lucide-svelte';
	import {
		api,
		type Folder,
		type OrganizePreview,
		type Track
	} from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { lyricsKind } from '$lib/format';
	import {
		currentFolderAndStem,
		extensionOf,
		renderOrganizeTemplate,
		splitOrganizePath
	} from '$lib/organize';
	import Cover from './Cover.svelte';
	import Modal from './Modal.svelte';
	import TagChipInput from './TagChipInput.svelte';

	let { track, onclose }: { track: Track; onclose: () => void } = $props();

	const initialTrack = untrack(() => track);

	type Tab = 'metadata' | 'lyrics' | 'file';

	let loadedTrack = $state<Track>(initialTrack);
	let activeTab = $state<Tab>('metadata');
	let folders = $state<Folder[]>([]);
	let saving = $state(false);
	let artworkBusy = $state(false);
	let lyricsBusy = $state(false);
	let dragActive = $state(false);
	let error = $state('');

	let title = $state(initialTrack.title);
	let artist = $state(initialTrack.artist);
	let albumArtist = $state(initialTrack.albumArtist);
	let album = $state(initialTrack.album);
	let releaseDate = $state(initialTrack.releaseDate ?? '');
	let year = $state(initialTrack.year ? String(initialTrack.year) : '');
	let trackNo = $state(initialTrack.trackNo ? String(initialTrack.trackNo) : '');
	let discNo = $state(initialTrack.discNo ? String(initialTrack.discNo) : '');
	let genre = $state(initialTrack.genre ?? '');
	let searchTags = $state<string[]>([...(initialTrack.tags ?? [])]);
	let metadataLocked = $state(initialTrack.metadataLocked);
	let writeTags = $state(false);
	let applyAlbumArtwork = $state(false);
	let albumScopeCount = $state(1);

	let lyricsText = $state('');
	let originalLyrics = $state('');
	let lyricsSource = $state<string | null>(initialTrack.lyricsSource);
	let lyricsLoaded = $state(false);

	let artUrlInput = $state('');
	let showUrlInput = $state(false);

	let currentFolder = $state('');
	let extension = $state(extensionOf(initialTrack.relPath, initialTrack.format));
	let targetFolder = $state('');
	let fileNameStem = $state('');
	let preview = $state<OrganizePreview | null>(null);
	let previewing = $state(false);
	let previewError = $state('');
	let previewToken = 0;
	let moving = $state(false);

	let fileInput = $state<HTMLInputElement | null>(null);
	const writable = $derived(libraryStore.status?.libraryWritable ?? false);
	const settings = $derived(settingsStore.value);
	const lyricsInfo = $derived(lyricsKind(lyricsText));
	const releaseValid = $derived(!releaseDate.trim() || /^\d{4}(-\d{2}-\d{2})?$/.test(releaseDate.trim()));
	const tagsDirty = $derived(!tagsEqual(searchTags, loadedTrack.tags ?? []));
	const metadataDirty = $derived(
		title !== loadedTrack.title ||
			artist !== loadedTrack.artist ||
			albumArtist !== loadedTrack.albumArtist ||
			album !== loadedTrack.album ||
			releaseDate !== (loadedTrack.releaseDate ?? '') ||
			year !== (loadedTrack.year ? String(loadedTrack.year) : '') ||
			trackNo !== (loadedTrack.trackNo ? String(loadedTrack.trackNo) : '') ||
			discNo !== (loadedTrack.discNo ? String(loadedTrack.discNo) : '') ||
			genre !== (loadedTrack.genre ?? '') ||
			tagsDirty ||
			metadataLocked !== loadedTrack.metadataLocked ||
			writeTags
	);
	const lyricsDirty = $derived(lyricsText !== originalLyrics);
	const dirty = $derived(metadataDirty || lyricsDirty);
	const canSave = $derived(
		dirty &&
			!saving &&
			title.trim().length > 0 &&
			artist.trim().length > 0 &&
			releaseValid
	);
	const currentPath = $derived(loadedTrack.relPath);

	onMount(() => {
		if (!libraryStore.status) void libraryStore.refreshStatus();
		if (!settingsStore.loaded) void settingsStore.load();
		void load();
	});

	$effect(() => {
		if (!writable) writeTags = false;
	});

	$effect(() => {
		const folder = targetFolder;
		const stem = fileNameStem;
		const token = ++previewToken;
		previewError = '';
		if (!writable || !stem.trim()) {
			preview = null;
			previewing = false;
			return;
		}
		previewing = true;
		const timer = setTimeout(async () => {
			try {
				const result = await api.organizePreview(loadedTrack.id, {
					targetFolder: folder,
					fileName: extension ? `${stem}.${extension}` : stem,
					pruneEmptyDirs: settings.pruneEmptyDirs
				});
				if (token === previewToken) preview = result;
			} catch (caught) {
				if (token === previewToken) {
					preview = null;
					previewError = caught instanceof Error ? caught.message : 'Could not preview this move';
				}
			} finally {
				if (token === previewToken) previewing = false;
			}
		}, 240);
		return () => clearTimeout(timer);
	});

	async function load() {
		try {
			const [fresh, lyrics, folderResult] = await Promise.all([
				api.track(track.id),
				api.lyrics(track.id),
				api.folders()
			]);
			loadedTrack = fresh;
			folders = folderResult.folders;
			applyFreshTrack(fresh);
			lyricsText = lyrics.synced || lyrics.plain || '';
			originalLyrics = lyricsText;
			lyricsSource = lyrics.source;
			lyricsLoaded = true;
			const current = currentFolderAndStem(fresh.relPath, fresh.format);
			currentFolder = current.folder;
			extension = current.extension || extensionOf(fresh.relPath, fresh.format);
			targetFolder = current.folder;
			fileNameStem = current.stem;
			if (fresh.album && fresh.album !== 'Unknown Album') {
				void api
					.tracks({ album: fresh.album, albumArtist: fresh.albumArtist, limit: 1 })
					.then((result) => (albumScopeCount = result.total))
					.catch(() => {});
			}
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load this track';
		}
	}

	function applyFreshTrack(fresh: Track) {
		loadedTrack = fresh;
		title = fresh.title;
		artist = fresh.artist;
		albumArtist = fresh.albumArtist;
		album = fresh.album;
		releaseDate = fresh.releaseDate ?? '';
		year = fresh.year ? String(fresh.year) : '';
		trackNo = fresh.trackNo ? String(fresh.trackNo) : '';
		discNo = fresh.discNo ? String(fresh.discNo) : '';
		genre = fresh.genre ?? '';
		searchTags = [...(fresh.tags ?? [])];
		metadataLocked = fresh.metadataLocked;
	}

	function handleClose() {
		if (dirty && !window.confirm('Discard unsaved metadata or lyrics changes?')) return;
		onclose();
	}

	function onReleaseDateInput() {
		if (!releaseDate.trim() && year) return;
		const match = /^(\d{4})/.exec(releaseDate.trim());
		if (match && !year.trim()) year = match[1];
	}

	function numberOrNull(value: string): number | null {
		const trimmed = value.trim();
		if (!trimmed) return null;
		const parsed = Number(trimmed);
		return Number.isFinite(parsed) ? parsed : null;
	}

	function tagsEqual(a: string[], b: string[]): boolean {
		return a.length === b.length && a.every((tag, index) => tag === b[index]);
	}

	async function saveChanges() {
		if (!canSave) return;
		saving = true;
		error = '';
		try {
			let nextTrack = loadedTrack;
			let warning = '';
			if (metadataDirty) {
				const result = await api.updateTrack(loadedTrack.id, {
					title: title.trim(),
					artist: artist.trim(),
					albumArtist: albumArtist.trim(),
					album: album.trim(),
					releaseDate: releaseDate.trim() || null,
					year: numberOrNull(year),
					trackNo: numberOrNull(trackNo),
					discNo: numberOrNull(discNo),
					genre: genre.trim() || null,
					tags: searchTags,
					metadataLocked,
					writeFileTags: writeTags && writable
				});
				nextTrack = result.track;
				warning = result.warning ?? '';
			}
			if (lyricsDirty) {
				await api.setLyrics(loadedTrack.id, lyricsText);
				nextTrack = await api.track(loadedTrack.id);
			}
			loadedTrack = nextTrack;
			originalLyrics = lyricsText;
			lyricsSource = nextTrack.lyricsSource;
			if (warning) toast.push(warning);
			toast.success('Changes saved');
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not save changes';
		} finally {
			saving = false;
		}
	}

	async function artworkScope() {
		return applyAlbumArtwork && album.trim() ? ('album' as const) : ('track' as const);
	}

	async function uploadArtwork(file: File) {
		if (!file || artworkBusy) return;
		artworkBusy = true;
		error = '';
		try {
			const result = await api.uploadTrackArtwork(loadedTrack.id, file, {
				scope: await artworkScope(),
				writeFileTags: writeTags && writable
			});
			loadedTrack = result.track;
			metadataLocked = result.track.metadataLocked;
			toast.success(`Cover art updated${result.updatedTracks && result.updatedTracks > 1 ? ` on ${result.updatedTracks} tracks` : ''}`);
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not update artwork';
		} finally {
			artworkBusy = false;
		}
	}

	async function loadArtworkFromUrl() {
		const url = artUrlInput.trim();
		if (!url) return;
		artworkBusy = true;
		error = '';
		try {
			const result = await api.uploadTrackArtwork(loadedTrack.id, { url }, {
				scope: await artworkScope(),
				writeFileTags: writeTags && writable
			});
			loadedTrack = result.track;
			metadataLocked = result.track.metadataLocked;
			showUrlInput = false;
			artUrlInput = '';
			toast.success('Cover art updated from URL');
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load artwork from that URL';
		} finally {
			artworkBusy = false;
		}
	}

	async function clearArtwork() {
		artworkBusy = true;
		error = '';
		try {
			const result = await api.deleteTrackArtwork(loadedTrack.id, { scope: await artworkScope() });
			loadedTrack = result.track;
			toast.push('Cover art cleared');
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not clear artwork';
		} finally {
			artworkBusy = false;
		}
	}

	function onDrop(event: DragEvent) {
		event.preventDefault();
		dragActive = false;
		const file = event.dataTransfer?.files?.[0];
		if (file) void uploadArtwork(file);
	}

	function onArtFileChange(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (file) void uploadArtwork(file);
	}

	async function fetchLyrics() {
		lyricsBusy = true;
		error = '';
		try {
			const result = await api.refreshLyrics(loadedTrack.id);
			if (!result.found) {
				toast.push('No lyrics found on LRCLIB');
				return;
			}
			const lyrics = await api.lyrics(loadedTrack.id);
			lyricsText = lyrics.synced || lyrics.plain || '';
			originalLyrics = lyricsText;
			lyricsSource = lyrics.source;
			loadedTrack = result.track;
			toast.success('Lyrics fetched — review before saving');
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not fetch lyrics';
		} finally {
			lyricsBusy = false;
		}
	}

	function applyTemplateToFile() {
		const rendered = renderOrganizeTemplate(
			settings.organizeTemplate,
			{
				artist,
				albumArtist,
				album,
				title,
				year: numberOrNull(year),
				releaseDate,
				trackNo: numberOrNull(trackNo),
				discNo: numberOrNull(discNo)
			},
			extension
		);
		const split = splitOrganizePath(rendered, extension);
		targetFolder = split.folder;
		fileNameStem = split.stem;
	}

	async function moveFile() {
		if (!preview || preview.unchanged || preview.collision || !writable || moving) return;
		if (dirty && !window.confirm('Move the file without saving metadata or lyrics changes?')) return;
		moving = true;
		error = '';
		try {
			const result = await api.organizeTrack(loadedTrack.id, {
				targetFolder,
				fileName: extension ? `${fileNameStem}.${extension}` : fileNameStem,
				pruneEmptyDirs: settings.pruneEmptyDirs
			});
			toast.success(result.moved ? `Moved to ${result.toRelPath}` : 'No path change');
			for (const sidecar of result.sidecarsMoved) toast.push(`Moved sidecar ${sidecar}`);
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not move or rename this file';
		} finally {
			moving = false;
		}
	}
</script>

<Modal open bare cls="workflow-modal edit-track-modal" onclose={handleClose}>
	<header class="workflow-head edit-head">
		<div class="edit-headrow">
			<div style="min-width:0">
				<div class="edit-headtitle">
					<strong>{loadedTrack.title}</strong>
					{#if loadedTrack.metadataLocked}
						<span class="badge locked"><Lock size={11} /> Locked</span>
					{/if}
				</div>
				<small class="mono muted">{loadedTrack.relPath}</small>
			</div>
			<button class="iconbtn" type="button" onclick={handleClose} aria-label="Close metadata editor">
				<X size={17} />
			</button>
		</div>
		<div class="chips edit-tabs" role="tablist" aria-label="Track editor sections">
			<button
				class="chip"
				class:active={activeTab === 'metadata'}
				type="button"
				role="tab"
				aria-selected={activeTab === 'metadata'}
				onclick={() => (activeTab = 'metadata')}
			>
				Metadata
			</button>
			<button
				class="chip"
				class:active={activeTab === 'lyrics'}
				type="button"
				role="tab"
				aria-selected={activeTab === 'lyrics'}
				onclick={() => (activeTab = 'lyrics')}
			>
				Lyrics
				{#if loadedTrack.hasLyrics || lyricsText}<span class="tabdot"></span>{/if}
			</button>
			<button
				class="chip"
				class:active={activeTab === 'file'}
				type="button"
				role="tab"
				aria-selected={activeTab === 'file'}
				onclick={() => (activeTab = 'file')}
			>
				File &amp; Folder
				{#if !writable}<span class="tabdot warn"></span>{/if}
			</button>
		</div>
	</header>

	<div class="workflow-scroll">
		{#if activeTab === 'metadata'}
			<div class="edit-metadata">
				<div class="artwork-column">
					<label
						class="artdrop"
						class:dragging={dragActive}
						aria-label="Cover artwork drop zone"
						ondragover={(event) => {
							event.preventDefault();
							dragActive = true;
						}}
						ondragleave={() => (dragActive = false)}
						ondrop={onDrop}
					>
						<Cover src={loadedTrack.artworkUrl} alt="" cls="coverfill" />
						{#if artworkBusy}
							<span class="artoverlay"><Loader2 size={20} class="spin" /></span>
						{:else if dragActive}
							<span class="artoverlay">Drop image</span>
						{/if}
						<input
							bind:this={fileInput}
							type="file"
							accept="image/png,image/jpeg,image/webp"
							hidden
							onchange={onArtFileChange}
						/>
					</label>
					<div class="artactions">
						<button class="tonal" type="button" onclick={() => fileInput?.click()} disabled={artworkBusy}>
							<Camera size={13} /> Upload cover
						</button>
						<button class="outlined" type="button" onclick={() => (showUrlInput = !showUrlInput)} disabled={artworkBusy}>
							<Link2 size={13} /> From URL
						</button>
						{#if showUrlInput}
							<div class="inlineinput">
								<input bind:value={artUrlInput} placeholder="https://…/cover.jpg" aria-label="Cover image URL" />
								<button class="tonal" type="button" onclick={loadArtworkFromUrl} disabled={artworkBusy || !artUrlInput.trim()}>
									Load
								</button>
							</div>
						{/if}
						<button
							class="textbtn danger"
							type="button"
							onclick={clearArtwork}
							disabled={artworkBusy || !loadedTrack.artworkUrl}
						>
							<Trash2 size={13} /> Clear
						</button>
					</div>
					<div class="albumscope">
						<button
							class="switch"
							class:on={applyAlbumArtwork}
							type="button"
							disabled={!album.trim()}
							onclick={() => (applyAlbumArtwork = !applyAlbumArtwork)}
							aria-pressed={applyAlbumArtwork}
							aria-label="Apply artwork to whole album"
						></button>
						<div>
							<strong>Apply artwork to whole album</strong>
							<small>
								{#if applyAlbumArtwork}
									Updates {albumScopeCount} tracks in “{album}”.
								{:else}
									Only this track’s cover changes.
								{/if}
							</small>
						</div>
					</div>
				</div>

				<div class="tagfields">
					<label class="span2">
						Title
						<input bind:value={title} maxlength="300" />
					</label>
					<label>
						Artist
						<input bind:value={artist} maxlength="300" />
					</label>
					<label>
						Album artist
						<input bind:value={albumArtist} />
					</label>
					<label class="span2">
						Album
						<input bind:value={album} />
					</label>
					<label class:invalid={!releaseValid}>
						Release date
						<input
							bind:value={releaseDate}
							oninput={onReleaseDateInput}
							placeholder="YYYY-MM-DD or YYYY"
						/>
						{#if !releaseValid}<small class="danger">Use YYYY or YYYY-MM-DD.</small>{/if}
					</label>
					<label>
						Year
						<input bind:value={year} type="number" min="1000" max="2999" placeholder="2024" />
					</label>
					<label>
						Track #
						<input bind:value={trackNo} type="number" min="1" />
					</label>
					<label>
						Disc #
						<input bind:value={discNo} type="number" min="1" />
					</label>
					<label class="span2">
						Genre
						<input bind:value={genre} list="hitori-genres" />
						<datalist id="hitori-genres">
							{#each libraryStore.status?.genres ?? [] as option (option)}
								<option value={option}></option>
							{/each}
						</datalist>
					</label>
					<div class="span2">
						<TagChipInput
							bind:tags={searchTags}
							suggestions={libraryStore.status?.tags ?? []}
							label="Search tags"
							placeholder="Add a tag and press Enter…"
							ariaLabel="Search tags"
						/>
					</div>
				</div>

				<div class="edit-persist">
					<div class="persistrow">
						<button
							class="switch"
							class:on={metadataLocked}
							type="button"
							onclick={() => (metadataLocked = !metadataLocked)}
							aria-pressed={metadataLocked}
							aria-label="Lock metadata from auto-overwrite"
						></button>
						<div>
							<strong>Lock metadata from auto-overwrite</strong>
							<small>Prevents batch auto-recognize from overwriting your edits.</small>
						</div>
					</div>
					<div class="persistrow">
						<label class="checkline">
							<input type="checkbox" bind:checked={writeTags} disabled={!writable} />
							Write tags to audio file
						</label>
						<span class="badge {writable ? 'ok' : 'warn'}">
							{writable ? 'Writable' : 'Read-only (:ro)'}
						</span>
					</div>
					{#if !writable}
						<p class="muted" style="font-size:10px;margin:4px 0 0">
							Library is mounted read-only. Database metadata still saves normally.
						</p>
					{/if}
				</div>
			</div>
		{:else if activeTab === 'lyrics'}
			<div class="lyrics-editor">
				<div class="lyricstoolbar">
					{#if lyricsInfo.kind === 'synced'}
						<span class="badge ok">Synced LRC · {lyricsInfo.lines} lines</span>
					{:else if lyricsInfo.kind === 'plain'}
						<span class="badge accent">Plain lyrics</span>
					{:else}
						<span class="badge">No lyrics</span>
					{/if}
					{#if lyricsSource}<span class="pill">{lyricsSource}</span>{/if}
					<span style="flex:1"></span>
					<button class="tonal" type="button" onclick={fetchLyrics} disabled={lyricsBusy}>
						{#if lyricsBusy}<Loader2 size={13} class="spin" />{:else}<Sparkles size={13} />{/if}
						Fetch from LRCLIB
					</button>
					<button class="outlined" type="button" onclick={() => (lyricsText = '')} disabled={!lyricsText}>
						Clear
					</button>
				</div>
				{#if !lyricsLoaded}<div class="loadingline">Loading lyrics…</div>{/if}
				<textarea
					class="lyricsarea"
					bind:value={lyricsText}
					placeholder="[00:12.40] Paste synced LRC or plain lyrics..."
					spellcheck="false"
				></textarea>
				<p class="muted" style="font-size:10.5px;margin:8px 0 0">
					Synced timestamps like <code>[01:23.45]</code> enable live line highlighting and click-to-seek in
					the expanded Now Playing sheet.
				</p>
			</div>
		{:else}
			<div class="filetab">
				{#if !writable}
					<div class="notice" role="alert">
						<AlertTriangle size={15} />
						<span>
							Music folder is mounted read-only. Remount writable to rename or move files. Database
							metadata still saves normally.
						</span>
					</div>
				{/if}

				<div class="filefield">
					<span class="filelabel">Current relative path</span>
					<span class="pathbox mono">{currentPath}</span>
				</div>

				<div class="templaterow">
					<button class="tonal" type="button" onclick={applyTemplateToFile} disabled={!writable}>
						<Sparkles size={13} /> Apply naming template
					</button>
					<span class="pill mono">{settings.organizeTemplate}</span>
				</div>

				<div class="destgrid">
					<label>
						Target folder
						<input bind:value={targetFolder} list="hitori-folders" disabled={!writable} placeholder="Empty = library root" />
						<datalist id="hitori-folders">
							{#each folders as folder (folder.path)}
								<option value={folder.path}>{folder.name}</option>
							{/each}
						</datalist>
					</label>
					<label>
						Filename
						<span class="filenamegroup">
							<input bind:value={fileNameStem} disabled={!writable} aria-label="Filename stem" />
							<span class="extpill">.{extension || 'audio'}</span>
						</span>
					</label>
				</div>

				<div class="movepreview">
					<span class="mono muted">{preview?.fromRelPath || currentPath}</span>
					<span class="arrow">→</span>
					<span class="mono {preview?.unchanged ? 'muted' : 'accent'}">
						{preview?.toRelPath || (targetFolder ? `${targetFolder}/${fileNameStem}.${extension}` : `${fileNameStem}.${extension}`)}
					</span>
					{#if previewing}<Loader2 size={12} class="spin" />{/if}
				</div>
				{#if preview?.unchanged}
					<p class="muted" style="font-size:10.5px;margin:4px 0 0">No path change.</p>
				{/if}
				{#if previewError}<p class="formerror" role="alert">{previewError}</p>{/if}
				{#if preview?.collision}
					<div class="notice" role="alert">
						<AlertTriangle size={15} />
						<span>A file already exists at this destination. Choose a different folder or filename.</span>
					</div>
				{/if}
			</div>
		{/if}

		{#if error}<p class="formerror" role="alert" style="margin:10px 22px 0">{error}</p>{/if}
	</div>

	<footer class="edit-footer">
		{#if activeTab === 'file'}
			<button class="outlined" type="button" onclick={handleClose}>Close</button>
			<button
				class="filled"
				type="button"
				onclick={moveFile}
				disabled={!writable || !preview || preview.unchanged || preview.collision || moving || previewing}
			>
				{#if moving}<Loader2 size={14} class="spin" />{:else}<MoveRight size={14} />{/if}
				{moving ? 'Moving…' : 'Move / Rename file'}
			</button>
		{:else}
			<button class="outlined" type="button" onclick={handleClose}>Cancel</button>
			<button class="filled" type="button" onclick={saveChanges} disabled={!canSave}>
				{#if saving}<Loader2 size={14} class="spin" />{:else}<Save size={14} />{/if}
				{saving ? 'Saving…' : 'Save changes'}
				{#if dirty}<span class="dirtydot"></span>{/if}
			</button>
		{/if}
	</footer>
</Modal>
