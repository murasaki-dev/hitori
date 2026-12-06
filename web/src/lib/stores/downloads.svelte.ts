// Live download jobs for the Discover page and sidebar badge.
//
// Polls only while a job is active, and refreshes the library once when a job
// finishes importing/matching so Library and Sidebar counts stay in sync.

import { api, type DownloadFormat, type DownloadJob, type DownloadQueueCounts, type DownloadRequest, type DownloadStatus } from './api';
import { libraryStore } from './library.svelte';
import { ui } from './ui.svelte';

const ACTIVE_STATUSES: DownloadStatus[] = ['queued', 'downloading', 'importing', 'matching'];
const FINISHED_STATUSES: DownloadStatus[] = ['completed', 'failed'];

function isActive(status: DownloadStatus) {
	return ACTIVE_STATUSES.includes(status);
}

class DownloadsStore {
	jobs = $state<DownloadJob[]>([]);
	counts = $state<DownloadQueueCounts | null>(null);
	loading = $state(false);
	loaded = $state(false);
	error = $state('');

	#timer: ReturnType<typeof setInterval> | null = null;
	#known = new Map<string, DownloadStatus>();
	#initialised = false;
	#notified = new Set<string>();

	get activeCount() {
		const local = this.jobs.filter((job) => isActive(job.status)).length;
		return Math.max(local, this.counts?.active ?? 0);
	}

	get queuedCount() {
		const local = this.jobs.filter((job) => job.status === 'queued').length;
		return Math.max(local, this.counts?.queued ?? 0);
	}

	get finishedCount() {
		return this.finishedJobs.length;
	}

	get failedCount() {
		return this.jobs.filter((job) => job.status === 'failed').length;
	}

	get activeJobs() {
		return this.jobs.filter((job) => isActive(job.status));
	}

	get finishedJobs() {
		return this.jobs.filter((job) => FINISHED_STATUSES.includes(job.status));
	}

	get completedJobs() {
		return this.jobs.filter((job) => job.status === 'completed');
	}

	get failedJobs() {
		return this.jobs.filter((job) => job.status === 'failed');
	}

	get hasFinished() {
		return this.finishedCount > 0;
	}

	ensureLoaded() {
		if (!this.loaded && !this.loading) void this.refresh(true);
	}

	async refresh(silent = false) {
		if (this.loading) return;
		this.loading = true;
		try {
			const result = await api.downloads();
			const next = result.jobs;
			let finishedImport = false;
			for (const job of next) {
				const previous = this.#known.get(job.id);
				if (
					this.#initialised &&
					job.status === 'completed' &&
					previous !== 'completed' &&
					job.trackId !== null &&
					!this.#notified.has(job.id)
				) {
					this.#notified.add(job.id);
					finishedImport = true;
				}
				this.#known.set(job.id, job.status);
			}
			for (const id of [...this.#known.keys()]) {
				if (!next.some((job) => job.id === id)) this.#known.delete(id);
			}
			this.#initialised = true;
			this.jobs = next;
			this.counts = result.counts ?? null;
			this.loaded = true;
			this.error = '';
			if (finishedImport) {
				void libraryStore.refresh();
				ui.bumpVersion();
			}
		} catch (caught) {
			this.error = caught instanceof Error ? caught.message : 'Could not load downloads';
			if (!silent) throw caught;
		} finally {
			this.loading = false;
			this.syncPolling();
		}
	}

	async enqueue(body: DownloadRequest): Promise<DownloadJob> {
		const result = await api.download(body);
		const job = result.job;
		this.jobs = [job, ...this.jobs.filter((item) => item.id !== job.id)];
		this.counts = null;
		this.#known.set(job.id, job.status);
		this.#initialised = true;
		this.loaded = true;
		this.error = '';
		this.startPolling();
		return job;
	}

	async retry(job: DownloadJob, format: DownloadFormat, options: { autoMatch: boolean; writeFileTags: boolean; organizeFile: boolean }) {
		const created = await this.enqueue({
			source: job.source,
			url: job.sourceUrl,
			title: job.sourceTitle,
			artist: job.sourceArtist,
			album: job.sourceAlbum,
			thumbnailUrl: job.thumbnailUrl,
			downloader: job.downloader,
			audioFormat: format,
			autoMatch: options.autoMatch,
			writeFileTags: options.writeFileTags,
			organizeFile: options.organizeFile
		});
		if (job.id !== created.id) {
			void this.dismiss(job.id);
		}
		return created;
	}

	async dismiss(id: string): Promise<boolean> {
		try {
			await api.dismissDownload(id);
			this.jobs = this.jobs.filter((job) => job.id !== id);
			this.counts = null;
			this.#known.delete(id);
			this.error = '';
			if (!this.activeCount) this.stopPolling();
			return true;
		} catch (caught) {
			this.error = caught instanceof Error ? caught.message : 'Could not dismiss this download';
			return false;
		}
	}

	async clearFinished(): Promise<number> {
		const ids = this.completedJobs.map((job) => job.id);
		if (!ids.length) return 0;
		const results = await Promise.allSettled(ids.map((id) => api.dismissDownload(id)));
		const deleted = new Set<string>();
		results.forEach((result, index) => {
			if (result.status === 'fulfilled') deleted.add(ids[index]);
		});
		this.jobs = this.jobs.filter((job) => !deleted.has(job.id));
		this.counts = null;
		for (const id of deleted) this.#known.delete(id);
		if (!this.activeCount) this.stopPolling();
		return deleted.size;
	}

	async clearFailed(): Promise<number> {
		const ids = this.failedJobs.map((job) => job.id);
		if (!ids.length) return 0;
		const results = await Promise.allSettled(ids.map((id) => api.dismissDownload(id)));
		const deleted = new Set<string>();
		results.forEach((result, index) => {
			if (result.status === 'fulfilled') deleted.add(ids[index]);
		});
		this.jobs = this.jobs.filter((job) => !deleted.has(job.id));
		this.counts = null;
		for (const id of deleted) this.#known.delete(id);
		if (!this.activeCount) this.stopPolling();
		return deleted.size;
	}

	/** Cancel every queued job server-side, including ones beyond the loaded page. */
	async cancelQueued(): Promise<number> {
		const result = await api.cancelQueuedDownloads();
		this.jobs = this.jobs.filter((job) => job.status !== 'queued');
		this.counts = null;
		await this.refresh(true);
		return result.cancelled;
	}

	async fetchJob(id: string) {
		const result = await api.getDownload(id);
		const job = result.job;
		const index = this.jobs.findIndex((item) => item.id === id);
		this.jobs =
			index >= 0
				? this.jobs.map((item) => (item.id === id ? job : item))
				: [job, ...this.jobs];
		this.#known.set(id, job.status);
		return job;
	}

	startPolling() {
		if (this.#timer) return;
		this.#timer = setInterval(() => void this.refresh(true), 1500);
	}

	stopPolling() {
		if (this.#timer) {
			clearInterval(this.#timer);
			this.#timer = null;
		}
	}

	syncPolling() {
		if (this.activeCount > 0) this.startPolling();
		else this.stopPolling();
	}
}

export const downloadsStore = new DownloadsStore();
