// Language variants for lyrics. Some providers (LRCLIB) bundle a Japanese line
// together with a Korean reading/translation or a romanized line using " / "
// separators. This module detects those bundles and exposes one variant per
// language so the Now Playing panel can offer tabs.

export type LyricsVariantKind = 'synced' | 'plain' | 'romaji' | 'english';

export interface LyricsVariant {
	id: string;
	label: string;
	kind: LyricsVariantKind;
	synced?: string;
	plain?: string;
	sourceVariantId?: string;
}

export interface StrippedLrcLine {
	prefix: string;
	body: string;
}

const TIMESTAMP_PREFIX = /^((?:\s*\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\])+)(.*)$/;
const KANA = /[\u3040-\u30ff\u31f0-\u31ff]/;
const KANJI = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/;
const HANGUL = /[\u1100-\u11ff\u3130-\u318f\uac00-\ud7af]/;
const NON_LATIN_SCRIPT =
	/[\u0370-\u03ff\u0400-\u052f\u0590-\u06ff\u0900-\u097f\u0e00-\u0e7f\u1100-\u11ff\u3040-\u30ff\u3130-\u318f\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]/;
const ACCENTED_LATIN = /[áàâäãåéèêëíìîïóòôöõúùûüñçßøæœýÿčćđšžłńśźżğışİ]/i;
const ENGLISH_STOPWORDS = new Set([
	'the', 'and', 'you', 'that', 'was', 'for', 'are', 'with', 'his', 'they', 'this', 'have', 'from',
	'not', 'but', 'what', 'all', 'were', 'when', 'your', 'can', 'said', 'there', 'each', 'which',
	'their', 'will', 'about', 'out', 'them', 'then', 'she', 'many', 'some', 'would', 'like', 'into',
	'just', 'know', 'take', 'come', 'could', 'than', 'now', 'down', 'been', 'here', 'where', 'never',
	'don', 'cant', 'wont', 'im', 'youre', 'its', 'my', 'me', 'we', 'our', 'love', 'heart', 'night'
]);
const LATIN_CHAR = /[a-z]/i;
const LETTER = /\p{L}/gu;

/** Split an LRC source into leading `[mm:ss.xx]` prefixes and their bodies. */
export function stripLrcTimestamps(text: string): StrippedLrcLine[] {
	return text
		.replace(/^\uFEFF/, '')
		.split(/\r?\n/)
		.map((raw) => {
			const match = raw.match(TIMESTAMP_PREFIX);
			if (!match) return { prefix: '', body: raw.trim() };
			return { prefix: match[1].trim(), body: match[2].trim() };
		});
}

function hasJapanese(text: string): boolean {
	return KANA.test(text) || KANJI.test(text);
}

function hasHangul(text: string): boolean {
	return HANGUL.test(text);
}

function mostlyLatin(text: string): boolean {
	const letters = text.match(LETTER);
	if (!letters?.length) return false;
	let latin = 0;
	for (const letter of letters) {
		if (LATIN_CHAR.test(letter)) latin += 1;
	}
	return latin / letters.length >= 0.6;
}

function splitSegments(body: string): string[] {
	return body
		.split(/\s+[/|]\s+/)
		.map((segment) => segment.trim())
		.filter(Boolean);
}

function dominantSegmentCount(counts: number[]): number | null {
	const tally = new Map<number, number>();
	for (const count of counts) {
		if (count >= 2) tally.set(count, (tally.get(count) ?? 0) + 1);
	}
	let best: number | null = null;
	let bestCount = 0;
	for (const [count, hits] of tally) {
		if (hits > bestCount) {
			best = count;
			bestCount = hits;
		}
	}
	if (best === null) return null;
	return bestCount / counts.length >= 0.8 ? best : null;
}

function likelyNonEnglish(text: string): boolean {
	const cleaned = stripLrcTimestamps(text)
		.map((line) => line.body)
		.join(' ')
		.trim();
	if (!cleaned) return false;
	if (NON_LATIN_SCRIPT.test(cleaned)) return true;
	const letters = cleaned.match(LETTER);
	if (!letters || letters.length < 24) return false;
	let accented = 0;
	for (const ch of letters) {
		if (ACCENTED_LATIN.test(ch)) accented += 1;
	}
	if (accented >= 3 && accented / letters.length >= 0.015) return true;
	const words = cleaned
		.toLowerCase()
		.replace(/['’]/g, '')
		.split(/[^a-z]+/)
		.filter((w) => w.length >= 2);
	if (words.length < 15) return false;
	let hits = 0;
	for (const w of words) {
		if (ENGLISH_STOPWORDS.has(w)) hits += 1;
	}
	return hits / words.length < 0.08;
}

function labelSegments(segments: string[], count: number): string[] {
	const labels: string[] = [];
	let sawJapanese = false;
	for (let index = 0; index < count; index += 1) {
		const text = segments[index] ?? '';
		const previous = index > 0 ? (segments[index - 1] ?? '') : '';
		const next = index + 1 < count ? (segments[index + 1] ?? '') : '';
		if (hasJapanese(text)) {
			labels.push(sawJapanese ? 'Japanese' : 'Original');
			sawJapanese = true;
		} else if (hasHangul(text)) {
			labels.push(hasHangul(next) ? 'Korean reading' : 'Korean translation');
		} else if (mostlyLatin(text)) {
			if (hasHangul(previous)) labels.push('Romanized');
			else if (hasJapanese(previous)) labels.push('Romaji');
			else if (!likelyNonEnglish(text)) labels.push('English');
			else labels.push('Translation');
		} else if (sawJapanese) {
			labels.push('Translation');
		} else {
			labels.push('Original');
		}
	}
	return labels;
}

function normalizedText(text: string): string {
	return stripLrcTimestamps(text)
		.map((line) => line.body)
		.join('\n')
		.replace(/\s+/g, ' ')
		.trim()
		.toLowerCase();
}

function ensureOriginalFirst(variants: LyricsVariant[]) {
	if (!variants.length) return;
	const originalIndex = variants.findIndex((variant) => variant.label === 'Original');
	if (originalIndex < 0) {
		variants[0] = { ...variants[0], label: 'Original' };
		return;
	}
	if (originalIndex > 0) {
		const [original] = variants.splice(originalIndex, 1);
		variants.unshift(original);
	}
}

/** Build the per-language tabs for a track's stored lyrics. */
export function buildLyricsVariants(
	lyrics: { synced?: string | null; plain?: string | null } | null
): LyricsVariant[] {
	const variants: LyricsVariant[] = [];
	if (!lyrics) return variants;

	const synced = lyrics.synced?.trim() ? lyrics.synced : null;
	if (synced) {
		const timed = stripLrcTimestamps(synced).filter((line) => line.prefix && line.body);
		const split = timed.map((line) => splitSegments(line.body));
		const segmentCount = dominantSegmentCount(split.map((segments) => segments.length));
		if (timed.length && segmentCount !== null) {
			const columns = Array.from({ length: segmentCount }, (_, index) =>
				split
					.map((segments) => segments[index] ?? '')
					.filter(Boolean)
					.join(' ')
			);
			const labels = labelSegments(columns, segmentCount);
			for (let index = 0; index < segmentCount; index += 1) {
				const text = timed
					.map((line, lineIndex) => `${line.prefix} ${split[lineIndex][index] ?? ''}`.trimEnd())
					.join('\n');
				variants.push({
					id: `segment-${index}`,
					label: labels[index] ?? 'Original',
					kind: 'synced',
					synced: text
				});
			}
		} else {
			variants.push({ id: 'original', label: 'Original', kind: 'synced', synced });
		}
	}

	const plain = lyrics.plain?.trim() ? lyrics.plain : null;
	if (plain) {
		const normalizedPlain = normalizedText(plain);
		const duplicate = variants.some(
			(variant) => variant.kind === 'synced' && normalizedText(variant.synced ?? '') === normalizedPlain
		);
		if (!duplicate) {
			const isEnglishPlain = mostlyLatin(plain) && !likelyNonEnglish(plain);
			variants.push({
				id: 'plain',
				label: isEnglishPlain ? 'English' : 'Translation',
				kind: 'plain',
				plain
			});
		}
	}

	ensureOriginalFirst(variants);

	const japaneseVariant = variants.find((variant) => {
		const text = (variant.kind === 'plain' ? variant.plain : variant.synced) ?? '';
		return hasJapanese(text);
	});
	const hasLatinSynced = variants.some(
		(variant) => variant.kind === 'synced' && mostlyLatin(variant.synced ?? '')
	);
	if (japaneseVariant && !hasLatinSynced) {
		variants.push({
			id: 'romaji',
			label: 'Romaji',
			kind: 'romaji',
			sourceVariantId: japaneseVariant.id
		});
	}

	const hasEnglish = variants.some((variant) => variant.label.toLowerCase() === 'english');
	const primary = variants[0];
	const primaryText = primary
		? ((primary.kind === 'plain' ? primary.plain : primary.synced) ?? '')
		: '';
	if (primary && !hasEnglish && likelyNonEnglish(primaryText)) {
		variants.push({
			id: 'english',
			label: 'English',
			kind: 'english',
			sourceVariantId: primary.id
		});
	}

	return variants;
}
