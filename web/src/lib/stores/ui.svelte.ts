import type { Album, Track } from './api';

export interface TrackMenuOptions {
	/** Called after an in-menu action changes the track (artwork/lyrics refresh). */
	onchanged?: () => void;
}

export interface TrackMenuState {
	x: number;
	y: number;
	track: Track;
	onchanged?: () => void;
}

export interface AlbumMenuState {
	x: number;
	y: number;
	album: Album;
}

class UiStore {
	drawerOpen = $state(false);
	lyricsEditing = $state(false);

	recognizeTrack = $state<Track | null>(null);
	editTrack = $state<Track | null>(null);
	organizeTracks = $state<number[] | null>(null);
	dataVersion = $state(0);

	trackMenu = $state<TrackMenuState | null>(null);
	albumMenu = $state<AlbumMenuState | null>(null);
	trackInfo = $state<Track | null>(null);
	tagTarget = $state<{ track: Track } | { trackIds: number[] } | null>(null);
	deleteTracks = $state<Track[] | null>(null);
	addToPlaylistIds = $state<number[] | null>(null);
	addToPlaylistDone = $state<(() => void) | null>(null);

	openDrawer() {
		this.drawerOpen = true;
	}

	closeDrawer() {
		this.drawerOpen = false;
	}

	toggleDrawer() {
		this.drawerOpen = !this.drawerOpen;
	}

	openRecognize(track: Track) {
		this.recognizeTrack = track;
	}

	closeRecognize() {
		this.recognizeTrack = null;
	}

	openEdit(track: Track) {
		this.editTrack = track;
	}

	closeEdit() {
		this.editTrack = null;
	}

	openOrganize(trackIds: number[]) {
		this.organizeTracks = [...trackIds];
	}

	closeOrganize() {
		this.organizeTracks = null;
	}

	/**
	 * Open the shared track context menu at the pointer. Keyboard activation
	 * (Enter/Space on the `…` button) reports (0, 0), so fall back to the
	 * trigger's bounding box only in that case.
	 */
	openTrackMenu(track: Track, event: MouseEvent, options: TrackMenuOptions = {}) {
		event.preventDefault();
		event.stopPropagation();
		this.albumMenu = null;
		let x = event.clientX;
		let y = event.clientY;
		if (x === 0 && y === 0) {
			const target = event.currentTarget as HTMLElement | null;
			const rect = target?.getBoundingClientRect?.();
			if (rect) {
				x = rect.right - 8;
				y = rect.bottom - 8;
			}
		}
		this.trackMenu = { x, y, track, onchanged: options.onchanged };
	}

	closeTrackMenu() {
		this.trackMenu = null;
	}

	openAlbumMenu(album: Album, event: MouseEvent) {
		event.preventDefault();
		event.stopPropagation();
		this.trackMenu = null;
		let x = event.clientX;
		let y = event.clientY;
		if (x === 0 && y === 0) {
			const target = event.currentTarget as HTMLElement | null;
			const rect = target?.getBoundingClientRect?.();
			if (rect) {
				x = rect.right - 8;
				y = rect.bottom - 8;
			}
		}
		this.albumMenu = { x, y, album };
	}

	closeAlbumMenu() {
		this.albumMenu = null;
	}

	openTrackInfo(track: Track) {
		this.trackMenu = null;
		this.trackInfo = track;
	}

	closeTrackInfo() {
		this.trackInfo = null;
	}

	openTrackTags(track: Track) {
		this.trackMenu = null;
		this.tagTarget = { track };
	}

	openBatchTags(trackIds: number[]) {
		this.trackMenu = null;
		this.tagTarget = { trackIds: [...trackIds] };
	}

	closeTrackTags() {
		this.tagTarget = null;
	}

	openDeleteTracks(tracks: Track[]) {
		this.trackMenu = null;
		this.deleteTracks = [...tracks];
	}

	closeDeleteTracks() {
		this.deleteTracks = null;
	}

	openAddToPlaylist(trackIds: number[], ondone?: () => void) {
		this.trackMenu = null;
		this.addToPlaylistIds = [...trackIds];
		this.addToPlaylistDone = ondone ?? null;
	}

	closeAddToPlaylist() {
		this.addToPlaylistIds = null;
		this.addToPlaylistDone = null;
	}

	notifyDataChanged() {
		this.dataVersion += 1;
	}

	/** Alias used by the download pipeline after a job imports/matches a track. */
	bumpVersion() {
		this.dataVersion += 1;
	}
}

export const ui = new UiStore();
