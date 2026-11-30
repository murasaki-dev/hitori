import { api, type Health, type LibraryStatus, type PlaylistSummary, type ScanReport } from './api';

class LibraryStore {
	status = $state<LibraryStatus | null>(null);
	playlists = $state<PlaylistSummary[]>([]);
	health = $state<Health | null>(null);
	loading = $state(false);
	error = $state('');
	lastScanAt = $state<number | null>(null);

	#refreshPromise: Promise<void> | null = null;
	#statusPromise: Promise<void> | null = null;

	get online() {
		return this.health !== null;
	}

	get scanning() {
		return this.status?.scanning ?? false;
	}

	get writable() {
		return this.status?.libraryWritable ?? false;
	}

	get unmatched() {
		return this.status?.unmatchedTracks ?? 0;
	}

	refresh(): Promise<void> {
		if (this.#refreshPromise) return this.#refreshPromise;
		this.loading = true;
		const run = (async () => {
			try {
				const [status, playlists, health] = await Promise.all([
					api.library(),
					api.playlists(),
					api.health()
				]);
				this.status = status;
				this.playlists = playlists.playlists;
				this.health = health;
				if (status.lastScan?.finishedAt) this.lastScanAt = status.lastScan.finishedAt;
				this.error = '';
			} catch (error) {
				this.error = error instanceof Error ? error.message : 'Could not reach the Hitori server';
				this.health = null;
			} finally {
				this.loading = false;
				this.#refreshPromise = null;
			}
		})();
		this.#refreshPromise = run;
		return run;
	}

	refreshStatus(): Promise<void> {
		if (this.#statusPromise) return this.#statusPromise;
		const run = (async () => {
			try {
				this.status = await api.library();
				if (this.status.lastScan?.finishedAt) this.lastScanAt = this.status.lastScan.finishedAt;
				this.health = await api.health();
			} catch (error) {
				this.error = error instanceof Error ? error.message : 'Could not reach the Hitori server';
				this.health = null;
			} finally {
				this.#statusPromise = null;
			}
		})();
		this.#statusPromise = run;
		return run;
	}

	async refreshPlaylists() {
		try {
			this.playlists = (await api.playlists()).playlists;
		} catch (error) {
			this.error = error instanceof Error ? error.message : 'Could not load playlists';
		}
	}

	async scan(): Promise<ScanReport | { started: boolean; scanning: boolean }> {
		const result = await api.scanLibrary();
		await this.refreshStatus();
		return result;
	}
}

export const libraryStore = new LibraryStore();
