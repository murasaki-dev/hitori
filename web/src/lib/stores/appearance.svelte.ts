// Live appearance state: instant boot from localStorage, then the server copy.
// Slider drags apply to the DOM synchronously and persist with a short debounce.

import { browser } from '$app/environment';
import { api, type Appearance, type UploadResult } from './api';
import { applyScheme } from '../theme';

export const DEFAULT_APPEARANCE: Appearance = {
	siteName: 'Hitori',
	tagline: '',
	theme: 'dark',
	accentColor: '#b6a0ff',
	uiOpacity: 94,
	glassBlur: 16,
	backgroundDim: 35,
	nowPlayingOpacity: 88,
	sidebarSide: 'left',
	sidebarCollapsed: false,
	sidebarWidth: 220,
	defaultView: 'grid',
	backgroundUrl: '',
	bannerUrl: '',
	logoUrl: '',
	faviconUrl: '',
	publicBaseUrl: ''
};

const CACHE_KEY = 'hitori-appearance-v1';

function iconType(url: string): string {
	const ext = url.split('?')[0].split('.').pop()?.toLowerCase();
	if (ext === 'png') return 'image/png';
	if (ext === 'jpg' || ext === 'jpeg') return 'image/jpeg';
	if (ext === 'webp') return 'image/webp';
	if (ext === 'gif') return 'image/gif';
	if (ext === 'ico') return 'image/x-icon';
	return 'image/svg+xml';
}

function readCache(): Appearance | null {
	if (!browser) return null;
	try {
		const raw = localStorage.getItem(CACHE_KEY);
		if (!raw) return null;
		const parsed = JSON.parse(raw) as Partial<Appearance>;
		return { ...DEFAULT_APPEARANCE, ...parsed };
	} catch {
		return null;
	}
}

class AppearanceStore {
	value = $state<Appearance>({ ...DEFAULT_APPEARANCE });
	loaded = $state(false);
	saveState = $state<'idle' | 'saving' | 'saved' | 'error'>('idle');
	lastError = $state('');

	#timer: ReturnType<typeof setTimeout> | null = null;
	#savedTimer: ReturnType<typeof setTimeout> | null = null;
	#pending: Partial<Appearance> = {};

	async boot() {
		if (!browser) return;
		const cached = readCache();
		if (cached) {
			this.value = cached;
			this.apply();
		}
		try {
			const live = await api.appearance();
			this.replace(live, false);
			this.loaded = true;
		} catch (error) {
			this.loaded = true;
			this.lastError = error instanceof Error ? error.message : 'Could not load appearance';
		}
	}

	replace(next: Appearance, persist = false) {
		this.value = { ...DEFAULT_APPEARANCE, ...next };
		this.apply();
		this.cache();
		if (persist) this.update({});
	}

	/** Apply a patch immediately, then persist it (debounced by default). */
	update(patch: Partial<Appearance>, options: { debounce?: boolean } = {}) {
		this.value = { ...this.value, ...patch };
		this.apply();
		this.cache();
		this.#pending = { ...this.#pending, ...patch };
		this.saveState = 'saving';

		if (this.#timer) clearTimeout(this.#timer);
		const wait = options.debounce === false ? 0 : 450;
		this.#timer = setTimeout(() => void this.flush(), wait);
	}	/** Send any queued appearance patch right away. */
	async flush() {
		if (this.#timer) {
			clearTimeout(this.#timer);
			this.#timer = null;
		}
		const patch = this.#pending;
		this.#pending = {};
		if (Object.keys(patch).length === 0) return;
		this.saveState = 'saving';
		try {
			const saved = await api.saveAppearance(patch);
			// Keep newer live values (e.g. a slider moved while the PUT was in flight).
			this.value = { ...saved, ...this.#pending };
			this.apply();
			this.cache();
			this.saveState = 'saved';
			this.lastError = '';
			if (this.#savedTimer) clearTimeout(this.#savedTimer);
			this.#savedTimer = setTimeout(() => {
				if (this.saveState === 'saved') this.saveState = 'idle';
			}, 2200);
			// A slider may have moved while the PUT was in flight; send that too.
			if (Object.keys(this.#pending).length) {
				this.#timer = setTimeout(() => void this.flush(), 250);
			}
		} catch (error) {
			this.saveState = 'error';
			this.lastError = error instanceof Error ? error.message : 'Could not save appearance';
		}
	}

	async reset() {
		const next = await api.resetAppearance();
		this.replace(next);
		this.saveState = 'saved';
	}

	async importJson(json: unknown) {
		const next = await api.importAppearance(json);
		this.replace(next);
		this.saveState = 'saved';
	}

	async removeImage(field: 'backgroundUrl' | 'bannerUrl' | 'logoUrl' | 'faviconUrl') {
		this.update({ [field]: '' }, { debounce: false });
	}

	async uploadImage(kind: 'background' | 'banner' | 'logo' | 'favicon', file: File): Promise<UploadResult> {
		const result = await api.upload(kind, file);
		const field = (
			{ background: 'backgroundUrl', banner: 'bannerUrl', logo: 'logoUrl', favicon: 'faviconUrl' } as const
		)[kind];
		this.update({ [field]: result.url }, { debounce: false });
		return result;
	}

	apply() {
		if (!browser) return;
		const v = this.value;
		applyScheme(v.accentColor, v.theme, {
			opacity: v.uiOpacity,
			blur: v.glassBlur,
			dim: v.backgroundDim,
			playerbarOpacity: v.nowPlayingOpacity
		});
		const root = document.documentElement;
		root.style.setProperty('--sidebar-width', `${v.sidebarWidth}px`);
		root.style.setProperty(
			'--hitori-wallpaper',
			v.backgroundUrl ? `url("${v.backgroundUrl.replaceAll('"', '%22')}")` : 'none'
		);
		// Only paint the dim veil when a wallpaper is actually configured.
		root.dataset.wallpaper = v.backgroundUrl ? 'on' : 'off';
		root.dataset.theme = v.theme === 'system' ? root.dataset.theme || 'dark' : v.theme;
		document.title = v.siteName.trim() || 'Hitori';

		const themeColor = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
		if (themeColor) {
			const bg = getComputedStyle(root).getPropertyValue('--hitori-window-bg').trim();
			if (bg) themeColor.content = bg;
		}

		let icon = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
		if (!icon) {
			icon = document.createElement('link');
			icon.rel = 'icon';
			document.head.appendChild(icon);
		}
		const favicon = v.faviconUrl || '/favicon.svg';
		icon.href = favicon;
		icon.type = iconType(favicon);
	}

	cache() {
		if (!browser) return;
		try {
			localStorage.setItem(CACHE_KEY, JSON.stringify(this.value));
		} catch {
			/* storage full / private mode */
		}
	}
}

export const appearanceStore = new AppearanceStore();
