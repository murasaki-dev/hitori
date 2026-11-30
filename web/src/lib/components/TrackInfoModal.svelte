<script lang="ts">
	import type { Track } from '$lib/stores/api';
	import { formatBitrate, formatBytes, formatDateTime, formatSampleRate, formatTime } from '$lib/format';
	import Modal from './Modal.svelte';
	import Cover from './Cover.svelte';

	let { track = null, onclose }: { track?: Track | null; onclose: () => void } = $props();
</script>

<Modal open={track !== null} title="Track information" onclose={onclose}>
	{#if track}
		<div class="modalbody">
			<div style="display:flex;gap:14px;align-items:center;margin-bottom:14px;min-width:0">
				<div style="width:96px;height:96px;border-radius:10px;overflow:hidden;flex:none">
					<Cover src={track.artworkUrl} alt="" cls="coverfill" />
				</div>
				<div style="min-width:0">
					<h3 style="margin:0;font-size:15px;overflow-wrap:anywhere">{track.title}</h3>
					<p style="margin:4px 0 0;font-size:11px;color:var(--muted)">
						{track.artist} · {track.album}
					</p>
					<p style="margin:6px 0 0;font-size:10px;color:var(--muted)">
						{formatTime(track.durationSecs)} · {track.format.toUpperCase()}
					</p>
				</div>
			</div>

			<dl class="infogrid">
				<dt>File path</dt>
				<dd><code>{track.relPath}</code></dd>
				<dt>Folder</dt>
				<dd>{track.folder || 'Library root'}</dd>
				<dt>Format</dt>
				<dd>{track.format.toUpperCase()}{formatBitrate(track.bitrate) ? ` · ${formatBitrate(track.bitrate)}` : ''}{formatSampleRate(track.sampleRate) ? ` · ${formatSampleRate(track.sampleRate)}` : ''}</dd>
				<dt>File size</dt>
				<dd>{formatBytes(track.sizeBytes)}</dd>
				<dt>Album artist</dt>
				<dd>{track.albumArtist || '—'}</dd>
				<dt>Track / disc</dt>
				<dd>{track.trackNo ?? '—'} / {track.discNo ?? '—'}</dd>
				<dt>Year</dt>
				<dd>{track.year ?? '—'}</dd>
				<dt>Genre</dt>
				<dd>{track.genre || '—'}</dd>
				<dt>Search tags</dt>
				<dd>
					{#if track.tags?.length}
						<span class="tagchips" style="display:inline-flex;vertical-align:middle">
							{#each track.tags as tag (tag)}
								<span class="tagchip static"><span class="tagchiptext">{tag}</span></span>
							{/each}
						</span>
					{:else}
						—
					{/if}
				</dd>
				<dt>Plays</dt>
				<dd class="tabular">{track.playCount.toLocaleString()}</dd>
				<dt>Last played</dt>
				<dd>{formatDateTime(track.lastPlayedAt)}</dd>
				<dt>Added</dt>
				<dd>{formatDateTime(track.addedAt)}</dd>
				<dt>Lyrics</dt>
				<dd>
					{track.hasLyrics ? `Available · ${track.lyricsSource || 'unknown source'}` : 'Not available'}
				</dd>
				<dt>Stream</dt>
				<dd><code>{track.streamUrl}</code></dd>
			</dl>

			<div class="modalfoot">
				<button class="outlined" type="button" onclick={onclose}>Close</button>
			</div>
		</div>
	{/if}
</Modal>
