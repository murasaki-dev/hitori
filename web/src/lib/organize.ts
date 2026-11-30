// Client-side mirror of the file organizer naming template used for live
// previews. The Rust backend remains the authority when files actually move.

export const DEFAULT_ORGANIZE_TEMPLATE = '{albumArtist}/{album}/{trackNo:02} - {title}';

export interface OrganizeFields {
	artist?: string | null;
	albumArtist?: string | null;
	album?: string | null;
	title?: string | null;
	year?: number | null;
	releaseDate?: string | null;
	trackNo?: number | null;
	discNo?: number | null;
}

export const ORGANIZE_TOKENS = [
	'{albumArtist}',
	'{artist}',
	'{album}',
	'{year}',
	'{discNo}',
	'{trackNo:02}',
	'{title}'
];

export function sanitizeComponent(value: string | null | undefined, fallback: string): string {
	const mapped = (value ?? '')
		.split('')
		.filter((character) => character.charCodeAt(0) >= 32)
		.map((character) =>
			['/', '\\', ':', '*', '?', '"', '<', '>', '|'].includes(character) ? '-' : character
		)
		.join('');
	const collapsed = mapped.split(/\s+/).filter(Boolean).join(' ');
	const trimmed = collapsed
		.replace(/^[ .-]+/, '')
		.replace(/[ .-]+$/, '')
		.slice(0, 140)
		.replace(/[ .]+$/, '');
	return !trimmed || trimmed === '.' || trimmed === '..' ? fallback : trimmed;
}

export function yearOf(fields: OrganizeFields): string {
	if (fields.year) return String(fields.year);
	const match = /^(\d{4})/.exec(fields.releaseDate ?? '');
	return match ? match[1] : 'Unknown Year';
}

export function renderOrganizeTemplate(
	template: string,
	fields: OrganizeFields,
	extension = ''
): string {
	const tpl = template.trim() || DEFAULT_ORGANIZE_TEMPLATE;
	const artist = sanitizeComponent(fields.artist, 'Unknown Artist');
	const albumArtist = sanitizeComponent(fields.albumArtist || fields.artist, 'Unknown Artist');
	const album = sanitizeComponent(fields.album, 'Unknown Album');
	const title = sanitizeComponent(fields.title, 'Unknown Track');
	const trackNo = fields.trackNo && fields.trackNo > 0 ? fields.trackNo : 0;
	const discNo = fields.discNo && fields.discNo > 0 ? fields.discNo : 1;

	let rendered = tpl
		.replace(/\\/g, '/')
		.replaceAll('{albumArtist}', albumArtist)
		.replaceAll('{artist}', artist)
		.replaceAll('{album}', album)
		.replaceAll('{title}', title)
		.replaceAll('{year}', yearOf(fields))
		.replaceAll('{trackNo:02}', String(trackNo).padStart(2, '0'))
		.replaceAll('{trackNo}', String(trackNo))
		.replaceAll('{discNo:02}', String(discNo).padStart(2, '0'))
		.replaceAll('{discNo}', String(discNo));

	let segments = rendered
		.split('/')
		.map((segment) => segment.trim())
		.filter(Boolean)
		.map((segment) => sanitizeComponent(segment, 'Unknown'));
	if (!segments.length) segments = [title];

	const cleanExt = extension.trim().replace(/^\./, '').toLowerCase();
	if (cleanExt) {
		const suffix = `.${cleanExt}`;
		let last = segments[segments.length - 1];
		if (last.toLowerCase().endsWith(suffix)) last = last.slice(0, -suffix.length);
		segments[segments.length - 1] = `${sanitizeComponent(last, 'Unknown Track')}.${cleanExt}`;
	}
	return segments.join('/');
}

export function splitOrganizePath(path: string, fallbackExt: string) {
	const cleanExt = fallbackExt.replace(/^\./, '').toLowerCase();
	const parts = path.split('/');
	const last = parts.pop() ?? '';
	const suffix = cleanExt ? `.${cleanExt}` : '';
	const stem = suffix && last.toLowerCase().endsWith(suffix)
		? last.slice(0, -suffix.length)
		: last.replace(/\.[^.]+$/, '');
	return { folder: parts.join('/'), stem, extension: cleanExt || last.split('.').pop() || '' };
}

export function extensionOf(relPath: string, format?: string | null): string {
	const match = /\.([^./]+)$/.exec(relPath);
	return (match?.[1] || format || '').toLowerCase();
}

export function currentFolderAndStem(relPath: string, format?: string | null) {
	const extension = extensionOf(relPath, format);
	const withoutExtension = extension && relPath.toLowerCase().endsWith(`.${extension}`)
		? relPath.slice(0, -(extension.length + 1))
		: relPath.replace(/\.[^.]+$/, '');
	const index = withoutExtension.lastIndexOf('/');
	return {
		folder: index >= 0 ? withoutExtension.slice(0, index) : '',
		stem: index >= 0 ? withoutExtension.slice(index + 1) : withoutExtension,
		extension
	};
}

export const SAMPLE_ORGANIZE_FIELDS: OrganizeFields = {
	artist: 'Neon Rain',
	albumArtist: 'Midnight Pulse',
	album: 'Glass Horizon',
	title: 'Neon Rain',
	year: 2026,
	releaseDate: '2026-03-14',
	trackNo: 1,
	discNo: 1
};

export function sampleTemplatePreview(template: string): string {
	return renderOrganizeTemplate(template, SAMPLE_ORGANIZE_FIELDS, 'flac');
}
