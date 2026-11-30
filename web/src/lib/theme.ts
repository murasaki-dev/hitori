// Material 3 dynamic colour for Hitori.
//
// `applyTheme` from Google's utilities only writes a subset of the Material 3
// roles, leaving the `surface-container-*` roles unstyled. We derive the whole
// role set from the seed's tonal palettes, then expose the translucent glass
// tokens Hitori's shell needs.

import { argbFromHex, hexFromArgb, themeFromSourceColor } from '@material/material-color-utilities';

export type ThemeMode = 'light' | 'dark' | 'system';

type BuiltTheme = ReturnType<typeof themeFromSourceColor>;

export interface SchemeOptions {
	opacity?: number;
	blur?: number;
	dim?: number;
	playerbarOpacity?: number;
	windowBgOverride?: string;
}

let cache: { seed: string; theme: BuiltTheme } | null = null;
let systemListenerAttached = false;
let lastMode: ThemeMode = 'dark';
let lastSeed = '#b6a0ff';
let lastOptions: SchemeOptions = {};

export const DEFAULT_SEED = '#b6a0ff';

export function buildTheme(seed: string): BuiltTheme {
	const key = /^#[0-9a-f]{6}$/i.test(seed) ? seed.toLowerCase() : DEFAULT_SEED;
	if (cache && cache.seed === key) return cache.theme;
	let theme: BuiltTheme;
	try {
		theme = themeFromSourceColor(argbFromHex(key));
	} catch {
		theme = themeFromSourceColor(argbFromHex(DEFAULT_SEED));
	}
	cache = { seed: key, theme };
	return theme;
}

export function prefersDark(mode: ThemeMode): boolean {
	if (mode === 'system') {
		return typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: dark)').matches;
	}
	return mode === 'dark';
}

/** Role -> [palette, light tone, dark tone]. Tones follow the M3 spec. */
const ROLES: Record<string, [string, number, number]> = {
	primary: ['primary', 40, 80],
	'on-primary': ['primary', 100, 20],
	'primary-container': ['primary', 90, 30],
	'on-primary-container': ['primary', 10, 90],
	secondary: ['secondary', 40, 80],
	'on-secondary': ['secondary', 100, 20],
	'secondary-container': ['secondary', 90, 30],
	'on-secondary-container': ['secondary', 10, 90],
	tertiary: ['tertiary', 40, 80],
	'on-tertiary': ['tertiary', 100, 20],
	'tertiary-container': ['tertiary', 90, 30],
	'on-tertiary-container': ['tertiary', 10, 90],
	error: ['error', 40, 80],
	'on-error': ['error', 100, 20],
	'error-container': ['error', 90, 30],
	'on-error-container': ['error', 10, 90],
	background: ['neutral', 98, 6],
	'on-background': ['neutral', 10, 90],
	surface: ['neutral', 98, 6],
	'on-surface': ['neutral', 10, 90],
	'surface-variant': ['neutralVariant', 90, 30],
	'on-surface-variant': ['neutralVariant', 30, 80],
	outline: ['neutralVariant', 50, 60],
	'outline-variant': ['neutralVariant', 80, 30],
	'surface-container-lowest': ['neutral', 100, 4],
	'surface-container-low': ['neutral', 96, 10],
	'surface-container': ['neutral', 94, 12],
	'surface-container-high': ['neutral', 92, 17],
	'surface-container-highest': ['neutral', 90, 22],
	'inverse-surface': ['neutral', 20, 90],
	'inverse-on-surface': ['neutral', 95, 20],
	'inverse-primary': ['primary', 80, 40],
	'surface-tint': ['primary', 40, 80]
};

/** Roles that become translucent when the glass effect is on. */
const SURFACE_ROLES = [
	'background',
	'surface',
	'surface-variant',
	'surface-container-lowest',
	'surface-container-low',
	'surface-container',
	'surface-container-high',
	'surface-container-highest'
];

function hexToRgb(hex: string): [number, number, number] | null {
	const match = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(hex.trim());
	if (!match) return null;
	let digits = match[1];
	if (digits.length === 3) digits = digits.split('').map((c) => c + c).join('');
	return [
		parseInt(digits.slice(0, 2), 16),
		parseInt(digits.slice(2, 4), 16),
		parseInt(digits.slice(4, 6), 16)
	];
}

function toRgba(hex: string, alpha: number): string {
	const rgb = hexToRgb(hex);
	if (!rgb) return hex;
	return `rgb(${rgb[0]} ${rgb[1]} ${rgb[2]} / ${alpha})`;
}

function clamp(value: number, min: number, max: number, fallback: number): number {
	const n = Number(value);
	if (!Number.isFinite(n)) return fallback;
	return Math.min(max, Math.max(min, n));
}

/**
 * Apply a seed + mode to :root as Material 3 custom properties plus the
 * Hitori glass tokens. Safe to call on every slider tick.
 */
export function applyScheme(seed: string, mode: ThemeMode = 'dark', options: SchemeOptions = {}) {
	if (typeof document === 'undefined') return;

	lastSeed = seed;
	lastMode = mode;
	lastOptions = options;

	const theme = buildTheme(seed);
	const dark = prefersDark(mode);
	const root = document.documentElement;
	const palettes = theme.palettes as unknown as Record<string, { tone(t: number): number }>;

	const values: Record<string, string> = {};
	for (const [role, [paletteName, lightTone, darkTone]] of Object.entries(ROLES)) {
		const palette = palettes[paletteName];
		if (!palette) continue;
		const hex = hexFromArgb(palette.tone(dark ? darkTone : lightTone));
		values[role] = hex;
		root.style.setProperty(`--md-sys-color-${role}`, hex);
	}

	// The window backdrop stays fully opaque, so translucent panels never show
	// the browser chrome through the app.
	const windowBg = options.windowBgOverride || values.surface || (dark ? '#100e15' : '#fbf8ff');
	root.style.setProperty('--hitori-window-bg', windowBg);

	const opacity = clamp(options.opacity ?? 94, 40, 100, 94);
	const alpha = opacity / 100;
	if (alpha < 1) {
		for (const role of SURFACE_ROLES) {
			if (values[role]) root.style.setProperty(`--md-sys-color-${role}`, toRgba(values[role], alpha));
		}
	}

	const blur = clamp(options.blur ?? 16, 0, 40, 16);
	const dim = clamp(options.dim ?? 35, 0, 85, 35);
	const playerbar = clamp(options.playerbarOpacity ?? 88, 40, 100, 88);
	const glassOn = blur > 0 && (alpha < 0.995 || playerbar / 100 < 0.995);

	root.dataset.glass = glassOn ? 'on' : 'off';
	root.dataset.theme = dark ? 'dark' : 'light';
	root.style.colorScheme = dark ? 'dark' : 'light';
	root.style.setProperty('--hitori-opacity', String(alpha));
	root.style.setProperty('--hitori-glass-blur', `${blur}px`);
	root.style.setProperty('--hitori-bg-dim', String(dim / 100));
	root.style.setProperty('--hitori-playerbar-opacity', String(playerbar / 100));
	if (values.primary) root.style.setProperty('--accent', values.primary);
	if (values['on-primary']) root.style.setProperty('--on-accent', values['on-primary']);

	if (!systemListenerAttached && typeof window !== 'undefined') {
		systemListenerAttached = true;
		window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => {
			if (lastMode === 'system') applyScheme(lastSeed, lastMode, lastOptions);
		});
	}
}

/** Re-apply the most recent scheme (after import/reset, or a system change). */
export function refreshScheme() {
	applyScheme(lastSeed, lastMode, lastOptions);
}
