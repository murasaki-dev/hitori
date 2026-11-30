import { api, type Settings } from './api';

export const DEFAULT_SETTINGS: Settings = {
	autoFetchArtwork: true,
	autoFetchLyrics: true,
	scrobbleThresholdSecs: 30,
	autoRecognize: false,
	writeTagsToFiles: false,
	organizeTemplate: '{albumArtist}/{album}/{trackNo:02} - {title}',
	pruneEmptyDirs: true,
	downloadFormat: 'mp3',
	autoMatchDownloads: true,
	organizeDownloads: true,
	spotifyClientId: '',
	hasSpotifyClientSecret: false
};

class SettingsStore {
	value = $state<Settings>({ ...DEFAULT_SETTINGS });
	loaded = $state(false);
	saving = $state(false);
	error = $state('');

	async load() {
		try {
			this.value = { ...DEFAULT_SETTINGS, ...(await api.settings()) };
			this.error = '';
		} catch (error) {
			this.error = error instanceof Error ? error.message : 'Could not load settings';
		} finally {
			this.loaded = true;
		}
	}

	async save(patch: Partial<Settings>) {
		const previous = { ...this.value };
		this.value = { ...this.value, ...patch };
		this.saving = true;
		try {
			this.value = { ...DEFAULT_SETTINGS, ...(await api.saveSettings(patch)) };
			this.error = '';
			return this.value;
		} catch (error) {
			this.value = previous;
			this.error = error instanceof Error ? error.message : 'Could not save settings';
			throw error;
		} finally {
			this.saving = false;
		}
	}
}

export const settingsStore = new SettingsStore();
