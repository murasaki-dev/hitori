<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import {
		AlertTriangle,
		Check,
		Link2,
		Loader2,
		Lock,
		Search,
		Sparkles,
		X
	} from 'lucide-svelte';
	import {
		api,
		type OrganizePreview,
		type RecognitionCandidate,
		type Track
	} from '$lib/stores/api';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { player } from '$lib/stores/player.svelte';
	import { settingsStore } from '$lib/stores/settings.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { formatTime } from '$lib/format';
	import { extensionOf, renderOrganizeTemplate, splitOrganizePath } from '$lib/organize';
	import Cover from './Cover.svelte';
	import Modal from './Modal.svelte';

	let { track, onclose }: { track: Track; onclose: () => void } = $props();

	const initialTrack = untrack(() => track);

	const providers = [
		{ id: 'all', label: 'All' },
		{ id: 'musicbrainz', label: 'MusicBrainz' },
		{ id: 'itunes', label: 'iTunes' },
		{ id: 'deezer', label: 'Deezer' }
	] as const;

	let loadedTrack = $state<Track>(initialTrack);
	let provider = $state<(typeof providers)[number]['id']>('all');
	let query = $state('');
	let candidates = $state<RecognitionCandidate[]>([]);
	let warnings = $state<string[]>([]);
	let warningsDismissed = $state(false);
	let selected = $state<RecognitionCandidate | null>(null);
	let searching = $state(false);
	let searched = $state(false);
	let error = $state('');

	let applyMetadata = $state(true);
	let applyArtwork = $state(true);
	let fetchLyrics = $state(true);
	let writeTags = $state(false);
	let organizeFile = $state(false);
	let applying = $state(false);
	let writeDefaultApplied = false;

	let preview = $state<OrganizePreview | null>(null);
	let previewLoading = $state(false);
	let previewError = $state('');
	let previewToken = 0;

	let queryInput = $state<HTMLInputElement | null>(null);
	let candidateList = $state<HTMLDivElement | null>(null);

	const writable = $derived(libraryStore.status?.libraryWritable ?? false);
	const settings = $derived(settingsStore.value);
	const noActions = $derived(
		!applyMetadata && !applyArtwork && !fetchLyrics && !writeTags && !organizeFile
	);
	const statusLabel = $derived(
		loadedTrack.metadataLocked
			? 'Locked'
			: loadedTrack.recognitionStatus === 'matched'
				? `Matched${loadedTrack.providerSource ? ` · ${loadedTrack.providerSource}` : ''}`
				: 'Unmatched'
	);
	const statusClass = $derived(
		loadedTrack.metadataLocked
			? 'locked'
			: loadedTrack.recognitionStatus === 'matched'
				? 'ok'
				: 'muted'
	);
	const fileName = $derived(loadedTrack.relPath.split('/').pop() || loadedTrack.relPath);
	const target = $derived.by(() => {
		if (!selected) return '';
		return renderOrganizeTemplate(
			settings.organizeTemplate,
			applyMetadata ? selected : loadedTrack,
			extensionOf(loadedTrack.relPath, loadedTrack.format)
		);
	});
	const previewFrom = $derived(preview?.fromRelPath || loadedTrack.relPath);
	const previewTo = $derived(preview?.toRelPath || target);
	const collision = $derived(preview?.collision ?? false);

	onMount(() => {
		if (!settingsStore.loaded) void settingsStore.load();
		if (!libraryStore.status) void libraryStore.refreshStatus();
		query = initialQuery(track);
		writeTags = settingsStore.value.writeTagsToFiles && writable;
		void refreshTrack();
		setTimeout(() => queryInput?.focus(), 80);
	});

	$effect(() => {
		if (!writable) {
			writeTags = false;
			organizeFile = false;
		}
	});

	$effect(() => {
		if (!writeDefaultApplied && settingsStore.loaded) {
			writeTags = settingsStore.value.writeTagsToFiles && writable;
			writeDefaultApplied = true;
		}
	});

	$effect(() => {
		const candidate = selected;
		const shouldPreview = candidate && organizeFile && writable;
		const token = ++previewToken;
		previewError = '';
		if (!shouldPreview) {
			preview = null;
			previewLoading = false;
			return;
		}
		previewLoading = true;
		const timer = setTimeout(async () => {
			const extension = extensionOf(loadedTrack.relPath, loadedTrack.format);
			const rendered = renderOrganizeTemplate(
				settings.organizeTemplate,
				applyMetadata ? candidate : loadedTrack,
				extension
			);
			const { folder, stem } = splitOrganizePath(rendered, extension);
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
					previewError = caught instanceof Error ? caught.message : 'Could not preview the target path';
				}
			} finally {
				if (token === previewToken) previewLoading = false;
			}
		}, 260);
		return () => clearTimeout(timer);
	});

	async function refreshTrack() {
		try {
			loadedTrack = await api.track(track.id);
		} catch {
			loadedTrack = track;
		}
	}

	function initialQuery(value: Track) {
		const title = value.title?.trim() ?? '';
		const artist = value.artist?.trim() ?? '';
		if (title && artist && !/^unknown artist$/i.test(artist)) return `${artist} ${title}`;
		const stem = (value.relPath.split('/').pop() || title).replace(/\.[^.]+$/, '');
		return stem.replace(/^\d+\s*[-._]\s*/, '').replaceAll('_', ' ').trim() || title;
	}

	function detectDirectLink(raw: string): 'musicbrainz' | 'itunes' | 'deezer' | null {
		const trimmed = raw.trim();
		if (!trimmed) return null;
		if (/^(?:mbid|musicbrainz):[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(trimmed)) {
			return 'musicbrainz';
		}
		if (!/^https?:\/\//i.test(trimmed)) return null;
		try {
			const parsed = new URL(trimmed);
			const host = parsed.hostname.toLowerCase();
			if (host === 'musicbrainz.org' || host === 'www.musicbrainz.org' || host === 'beta.musicbrainz.org') {
				if (/^\/(?:recording|track|release)\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i.test(parsed.pathname)) {
					return 'musicbrainz';
				}
			}
			if (
				host === 'music.apple.com' ||
				host === 'itunes.apple.com' ||
				host === 'geo.music.apple.com' ||
				host === 'geo.itunes.apple.com'
			) {
				if (/^\/(?:[a-z]{2}\/)?(?:album|song)\//i.test(parsed.pathname)) {
					return 'itunes';
				}
			}
			if (host === 'link.deezer.com' || host === 'deezer.page.link') {
				return parsed.pathname.length > 1 ? 'deezer' : null;
			}
			if (host === 'deezer.com' || host === 'www.deezer.com' || host === 'm.deezer.com') {
				if (/\/track\/\d+/.test(parsed.pathname)) {
					return 'deezer';
				}
			}
		} catch {
			return null;
		}
		return null;
	}

	const detectedLink = $derived(detectDirectLink(query));
	const detectedLinkLabel = $derived(
		detectedLink === 'musicbrainz'
			? 'MusicBrainz direct link detected'
			: detectedLink === 'itunes'
				? 'Apple Music / iTunes direct link detected'
				: detectedLink === 'deezer'
					? 'Deezer direct link detected'
					: ''
	);

	function providerParams(): string[] | undefined {
		return provider === 'all' ? undefined : [provider];
	}

	async function runSearch(auto = false) {
		const q = query.trim();
		if (!q) {
			error = 'Enter a search query or paste a MusicBrainz, Apple Music, or Deezer link.';
			return;
		}
		const linkKind = detectDirectLink(q);
		searching = true;
		error = '';
		warningsDismissed = false;
		if (!auto || linkKind) {
			selected = null;
			candidates = [];
		}
		try {
			const result = linkKind
				? await api.recognitionLookup({ url: q, trackId: loadedTrack.id })
				: await api.recognitionSearch({
						q,
						providers: providerParams(),
						trackId: loadedTrack.id
					});
			candidates = result.candidates;
			warnings = result.warnings;
			searched = true;
			if (result.directLookup || linkKind) {
				if (candidates.length === 1) {
					selected = candidates[0];
				} else if (!candidates.length && !warnings.length) {
					error = 'No track found for that direct link.';
				}
			} else if (auto) {
				const best = candidates[0];
				if (best && best.score >= 0.78) {
					selected = best;
					toast.success(`Auto-match selected ${Math.round(best.score * 100)}% confidence`);
				} else {
					selected = null;
					toast.push(
						best
							? `No confident match — best is ${Math.round(best.score * 100)}%`
							: 'No confident match found'
					);
				}
			}
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Recognition search failed';
		} finally {
			searching = false;
		}
	}

	function select(candidate: RecognitionCandidate) {
		selected = candidate;
	}

	function providerLabel(id: string) {
		return (
			{
				musicbrainz: 'MusicBrainz',
				itunes: 'iTunes',
				deezer: 'Deezer'
			}[id.toLowerCase()] ?? id
		);
	}

	function releaseLabel(candidate: RecognitionCandidate) {
		if (candidate.releaseDate) return candidate.releaseDate;
		if (candidate.year) return String(candidate.year);
		return '';
	}

	function diffClass(diff: number) {
		const abs = Math.abs(diff);
		return abs <= 2 ? 'ok' : abs <= 6 ? 'warn' : 'danger';
	}

	function diffLabel(diff: number) {
		if (Math.abs(diff) < 0.05) return '±0.0s';
		return `${diff > 0 ? '+' : ''}${diff.toFixed(1)}s`;
	}

	function confidenceClass(score: number) {
		return score >= 0.85 ? 'ok' : score >= 0.65 ? 'warn' : 'muted';
	}

	function candidateKey(candidate: RecognitionCandidate) {
		return `${candidate.provider}:${candidate.providerId}`;
	}

	function candidateKeydown(event: KeyboardEvent) {
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		const buttons = Array.from(
			candidateList?.querySelectorAll<HTMLButtonElement>('.candidatecard') ?? []
		);
		if (!buttons.length) return;
		event.preventDefault();
		const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
		const next = (current + (event.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length;
		buttons[next]?.focus();
	}

	async function applyMatch() {
		if (!selected || noActions || applying) return;
		applying = true;
		error = '';
		try {
			const result = await api.matchTrack(loadedTrack.id, {
				candidate: selected,
				applyMetadata,
				applyArtwork,
				fetchLyrics,
				writeFileTags: writeTags && writable,
				organizeFile: organizeFile && writable && !collision,
				lockMetadata: true
			});
			const bits: string[] = [];
			if (applyMetadata) bits.push('metadata');
			if (result.artworkApplied) bits.push('artwork');
			if (result.lyricsFound) bits.push('lyrics');
			if (result.fileTagsWritten) bits.push('file tags');
			if (result.movedTo) bits.push(`moved to ${result.movedTo}`);
			toast.success(bits.length ? `Match applied: ${bits.join(', ')}` : 'Match applied');
			for (const warning of result.warnings) toast.push(warning);
			if (result.track) {
				player.updateTrackMetadata(result.track, {
					refreshLyrics: Boolean(result.lyricsFound || fetchLyrics)
				});
			}
			ui.notifyDataChanged();
			await libraryStore.refreshStatus();
			onclose();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not apply this match';
		} finally {
			applying = false;
		}
	}
</script>

<Modal open bare cls="workflow-modal recognize-modal" onclose={onclose}>
	<header class="workflow-head">
		<div class="workflow-eyebrow">
			<span>RECOGNIZE TRACK</span>
			<button class="iconbtn" type="button" onclick={onclose} aria-label="Close recognition">
				<X size={17} />
			</button>
		</div>
		<div class="recognize-track">
			<div class="recognize-thumb">
				<Cover src={loadedTrack.artworkUrl} alt="" cls="coverfill" />
			</div>
			<div class="recognize-tracktext">
				<strong>{loadedTrack.title}</strong>
				<small>
					<span class="mono">{fileName}</span>
					<span class="sep">·</span>
					<span class="tabular">{formatTime(loadedTrack.durationSecs)}</span>
					<span class="sep">·</span>
					<span class="pill">{loadedTrack.format.toUpperCase()}</span>
				</small>
			</div>
			<div class="recognize-status">
				<span class="badge {statusClass}">
					{#if loadedTrack.metadataLocked}<Lock size={11} />{/if}
					{statusLabel}
				</span>
				{#if loadedTrack.metadataLocked}
					<small>Applying a match will update this locked track.</small>
				{/if}
			</div>
		</div>
	</header>

	<div class="recognize-search">
		<div class="chips" role="tablist" aria-label="Recognition providers">
			{#each providers as option (option.id)}
				<button
					class="chip"
					class:active={provider === option.id}
					type="button"
					role="tab"
					aria-selected={provider === option.id}
					onclick={() => (provider = option.id)}
				>
					{option.label}
				</button>
			{/each}
		</div>
		<div class="recognize-searchrow">
			<div class="searchfield">
				<Search size={15} />
				<input
					bind:this={queryInput}
					bind:value={query}
					onkeydown={(event) => {
						if (event.key === 'Enter') void runSearch();
					}}
					placeholder="Artist, title, filename, or paste a MusicBrainz / Apple Music / Deezer link…"
					aria-label="Recognition search query or direct track link"
				/>
				{#if query}
					<button class="searchclear" type="button" aria-label="Clear search" onclick={() => (query = '')}>
						<X size={14} />
					</button>
				{/if}
			</div>
			<button class="tonal" type="button" onclick={() => runSearch()} disabled={searching}>
				{#if searching}
					<Loader2 size={14} class="spin" />
				{:else if detectedLink}
					<Link2 size={14} />
				{:else}
					<Search size={14} />
				{/if}
				{detectedLink ? 'Look up link' : 'Search'}
			</button>
			<button
				class="outlined"
				type="button"
				onclick={() => runSearch(true)}
				disabled={searching || Boolean(detectedLink)}
				title={detectedLink ? 'Use Look up link for direct URLs' : 'Search providers and pick the closest score'}
			>
				<Sparkles size={14} /> Auto-match
			</button>
		</div>
		{#if detectedLink}
			<p class="muted" style="font-size:11px;margin:6px 0 0;display:flex;align-items:center;gap:6px">
				<Link2 size={12} /> {detectedLinkLabel} — press Enter or Look up link to load metadata directly.
			</p>
		{/if}
		{#if error}<p class="formerror" role="alert">{error}</p>{/if}
	</div>

	<div
		class="recognize-results"
		bind:this={candidateList}
		role="group"
		aria-label="Recognition results"
	>
		{#if warnings.length && !warningsDismissed}
			<div class="notice slim" style="margin-bottom:10px">
				<AlertTriangle size={14} />
				<span>{warnings.join(' · ')}</span>
				<button class="iconbtn" type="button" aria-label="Dismiss provider warnings" onclick={() => (warningsDismissed = true)}>
					<X size={13} />
				</button>
			</div>
		{/if}

		{#if searching}
			<div class="recognize-skeletons" aria-label="Loading matches">
				{#each [0, 1, 2] as index (index)}
					<div class="candidatecard skeleton">
						<div class="skeletonart"></div>
						<div class="skeletonlines"><span></span><span></span><span></span></div>
					</div>
				{/each}
			</div>
		{:else if candidates.length}
			{#each candidates as candidate (candidateKey(candidate))}
				<button
					class="candidatecard"
					class:selected={selected === candidate}
					type="button"
					onclick={() => select(candidate)}
					onkeydown={candidateKeydown}
					aria-pressed={selected === candidate}
				>
					<span class="candidateart">
						<Cover src={candidate.artworkUrl} alt="" cls="coverfill" />
					</span>
					<span class="candidatemeta">
						<strong>{candidate.title}</strong>
						<span class="candidateline">
							<span>{candidate.artist}</span>
							{#if candidate.album}<span class="sep">·</span><span class="muted">{candidate.album}</span>{/if}
						</span>
						<span class="candidatepills">
							{#if releaseLabel(candidate)}<span class="pill">{releaseLabel(candidate)}</span>{/if}
							{#if candidate.trackNo || candidate.discNo}
								<span class="pill">
									{#if candidate.discNo && candidate.discNo > 1}Disc {candidate.discNo} · {/if}Track {candidate.trackNo ?? '—'}
								</span>
							{/if}
							{#if candidate.durationSecs}
								<span class="pill tabular">{formatTime(candidate.durationSecs)}</span>
							{/if}
							{#if candidate.durationDiffSecs != null}
								<span class="badge {diffClass(candidate.durationDiffSecs)} tabular">
									{diffLabel(candidate.durationDiffSecs)}
								</span>
							{/if}
						</span>
					</span>
					<span class="candidateconfidence">
						<span class="badge">{providerLabel(candidate.provider)}</span>
						<span class="confidencescore {confidenceClass(candidate.score)} tabular">
							{Math.round(candidate.score * 100)}%
						</span>
						<span class="confidencebar {confidenceClass(candidate.score)}">
							<span style="width:{Math.round(candidate.score * 100)}%"></span>
						</span>
					</span>
					{#if selected === candidate}
						<span class="candidatecheck" aria-hidden="true"><Check size={12} /></span>
					{/if}
				</button>
			{/each}
		{:else if searched}
			<div class="recognize-empty">
				<Search size={22} />
				<strong>No matches found</strong>
				<span>Try trimming extra brackets/credits, or paste a direct MusicBrainz, Apple Music, or Deezer link.</span>
			</div>
		{:else}
			<div class="recognize-empty">
				<Sparkles size={22} />
				<strong>Find the right release</strong>
				<span>Search the enabled providers, Auto-match, or paste a direct MusicBrainz, Apple Music / iTunes, or Deezer track link.</span>
			</div>
		{/if}
	</div>

	<footer class="recognize-footer">
		<div class="recognize-options">
			<label class="checkline">
				<input type="checkbox" bind:checked={applyMetadata} />
				Metadata
			</label>
			<label class="checkline">
				<input type="checkbox" bind:checked={applyArtwork} />
				Cover art
			</label>
			<label class="checkline">
				<input type="checkbox" bind:checked={fetchLyrics} />
				Fetch lyrics (LRCLIB)
			</label>
			<label class="checkline" class:disabled={!writable} title={!writable ? 'Library is mounted read-only. Database metadata still saves normally.' : ''}>
				<input type="checkbox" bind:checked={writeTags} disabled={!writable} />
				Write tags to file
				{#if !writable}<span class="ro-tag">(:ro)</span>{/if}
			</label>
			<label class="checkline" class:disabled={!writable} title={!writable ? 'Library is mounted read-only. Database metadata still saves normally.' : ''}>
				<input type="checkbox" bind:checked={organizeFile} disabled={!writable} />
				Rename &amp; move file
				{#if !writable}<span class="ro-tag">(:ro)</span>{/if}
			</label>
		</div>

		{#if organizeFile && selected}
			<div class="movepreview" class:collision>
				<span class="mono muted">{previewFrom}</span>
				<span class="arrow">→</span>
				<span class="mono accent">{previewTo || '…'}</span>
				{#if previewLoading}<Loader2 size={12} class="spin" />{/if}
			</div>
			{#if collision}
				<p class="formerror" role="alert">Destination exists — rename will be skipped or require manual path.</p>
			{:else if previewError}
				<p class="formerror" role="alert">{previewError}</p>
			{/if}
		{/if}

		<div class="recognize-actions">
			<button class="outlined" type="button" onclick={onclose}>Cancel</button>
			<button
				class="filled"
				type="button"
				onclick={applyMatch}
				disabled={!selected || applying || noActions || (organizeFile && (collision || Boolean(previewError)))}
			>
				{#if applying}<Loader2 size={14} class="spin" />{/if}
				{applying ? 'Applying…' : 'Apply match'}
			</button>
		</div>
	</footer>
</Modal>
