import type { PlaylistDetail } from './stores/api';

export function formatTime(seconds: number | null | undefined): string {
	const total = Math.max(0, Math.floor(Number(seconds) || 0));
	const h = Math.floor(total / 3600);
	const m = Math.floor((total % 3600) / 60);
	const s = total % 60;
	if (h > 0) return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
	return `${m}:${String(s).padStart(2, '0')}`;
}

export function formatDurationLong(seconds: number | null | undefined): string {
	const total = Math.max(0, Math.round(Number(seconds) || 0));
	if (total === 0) return '0 min';
	const h = Math.floor(total / 3600);
	const m = Math.round((total % 3600) / 60);
	if (h > 0) return `${h} hr ${m} min`;
	return `${Math.max(1, m)} min`;
}

export function formatBytes(bytes: number | null | undefined): string {
	const n = Number(bytes) || 0;
	if (n < 1024) return `${n} B`;
	const units = ['KB', 'MB', 'GB', 'TB'];
	let value = n / 1024;
	let unit = 0;
	while (value >= 1024 && unit < units.length - 1) {
		value /= 1024;
		unit++;
	}
	return `${value.toFixed(value >= 100 ? 0 : value >= 10 ? 1 : 2)} ${units[unit]}`;
}

export function formatCount(n: number | null | undefined): string {
	return new Intl.NumberFormat().format(Number(n) || 0);
}

export function formatDate(ts: number | null | undefined): string {
	if (!ts) return '—';
	return new Date(ts * 1000).toLocaleDateString(undefined, {
		year: 'numeric',
		month: 'short',
		day: 'numeric'
	});
}

export function formatDateTime(ts: number | null | undefined): string {
	if (!ts) return '—';
	return new Date(ts * 1000).toLocaleString(undefined, {
		year: 'numeric',
		month: 'short',
		day: 'numeric',
		hour: '2-digit',
		minute: '2-digit'
	});
}

export function timeAgo(ts: number | null | undefined): string {
	if (!ts) return '—';
	const diff = Math.max(0, Date.now() / 1000 - ts);
	if (diff < 60) return 'just now';
	if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
	if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
	if (diff < 86400 * 7) return `${Math.floor(diff / 86400)}d ago`;
	return formatDate(ts);
}

export function formatBitrate(bitrate: number | null | undefined): string {
	const n = Number(bitrate) || 0;
	if (!n) return '';
	return n >= 1000 ? `${(n / 1000).toFixed(1)} Mbps` : `${n} kbps`;
}

export function formatSampleRate(rate: number | null | undefined): string {
	const n = Number(rate) || 0;
	if (!n) return '';
	return `${(n / 1000).toFixed(n % 1000 === 0 ? 0 : 1)} kHz`;
}

export function streamUrlFor(track: { id: number; browserNative: boolean }): string {
	return track.browserNative
		? `/api/tracks/${track.id}/stream`
		: `/api/tracks/${track.id}/stream?transcode=mp3`;
}

export function downloadBlob(filename: string, data: BlobPart, type: string) {
	const blob = new Blob([data], { type });
	const url = URL.createObjectURL(blob);
	const link = document.createElement('a');
	link.href = url;
	link.download = filename;
	document.body.appendChild(link);
	link.click();
	link.remove();
	setTimeout(() => URL.revokeObjectURL(url), 2000);
}

export function safeFilename(name: string): string {
	return (
		name
			.replace(/[\\/:*?"<>|]+/g, '-')
			.replace(/\s+/g, ' ')
			.trim()
			.slice(0, 120) || 'hitori'
	);
}

export function downloadM3U(playlist: Pick<PlaylistDetail, 'name' | 'tracks'>) {
	const origin = typeof location !== 'undefined' ? location.origin : '';
	const lines = ['#EXTM3U', `#PLAYLIST:${playlist.name}`];
	for (const entry of playlist.tracks) {
		const t = entry.track;
		lines.push(`#EXTINF:${Math.round(t.durationSecs)},${t.artist} - ${t.title}`);
		lines.push(`${origin}${streamUrlFor(t)}`);
	}
	downloadBlob(`${safeFilename(playlist.name)}.m3u`, lines.join('\n'), 'audio/x-mpegurl');
}

export function lyricsKind(text: string): { kind: 'synced' | 'plain' | 'empty'; lines: number } {
	const trimmed = text.trim();
	if (!trimmed) return { kind: 'empty', lines: 0 };
	const timed = [...trimmed.matchAll(/\[(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?\]/g)];
	if (timed.length) {
		return {
			kind: 'synced',
			lines: trimmed
				.split(/\r?\n/)
				.filter((line) => /\[\d{1,3}:\d{2}/.test(line) && line.replace(/\[[^\]]*\]/g, '').trim()).length
		};
	}
	return { kind: 'plain', lines: trimmed.split(/\r?\n/).filter((line) => line.trim()).length };
}
