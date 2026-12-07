// Typed client for the Hitori Rust API (src/api.rs). Every request goes through
// one wrapper so errors always surface the backend's `{ "error": "..." }` body.

export interface Health {
	status: string;
	version: string;
	tracks: number;
}

export interface Track {
	id: number;
	title: string;
	artist: string;
	albumArtist: string;
	album: string;
	trackNo: number | null;
	discNo: number | null;
	year: number | null;
	releaseDate: string | null;
	genre: string | null;
	durationSecs: number;
	bitrate: number | null;
	sampleRate: number | null;
	format: string;
	sizeBytes: number;
	artworkUrl: string | null;
	artworkSource: string | null;
	lyricsSource: string | null;
	hasLyrics: boolean;
	mbid: string | null;
	providerSource: string | null;
	metadataLocked: boolean;
	recognitionStatus: string;
	playCount: number;
	lastPlayedAt: number | null;
	addedAt: number;
	relPath: string;
	folder: string;
	streamUrl: string;
	browserNative: boolean;
	/** Custom search tags. Optional because older payloads omit the field. */
	tags?: string[];
	/** Fields a search query matched: title, artist, album, tags, lyrics. */
	matchedIn?: string[];
	/** Excerpt around the query match when the search hit lyrics. */
	lyricSnippet?: string | null;
}

export interface TagCount {
	tag: string;
	count: number;
}

export interface TrackList {
	tracks: Track[];
	total: number;
	limit: number;
	offset: number;
}

export interface Album {
	album: string;
	albumArtist: string;
	trackCount: number;
	durationSecs: number;
	year: number | null;
	firstTrackId: number;
	artworkUrl: string | null;
	addedAt: number;
	playCount: number;
}

export interface Artist {
	artist: string;
	trackCount: number;
	albumCount: number;
	artworkUrl: string | null;
	playCount: number;
	durationSecs: number;
}

export interface Folder {
	path: string;
	name: string;
	trackCount: number;
	durationSecs: number;
}

export interface Lyrics {
	trackId: number;
	synced: string | null;
	plain: string | null;
	source: string | null;
}

export interface LyricsSearchResult {
	id: string;
	source: 'lrclib' | 'netease' | 'lyricsify' | string;
	title: string;
	artist: string;
	album: string;
	durationSecs: number | null;
	hasSynced: boolean;
	synced: string | null;
	plain: string | null;
}

export interface PlaylistSummary {
	id: number;
	name: string;
	description: string;
	coverUrl: string | null;
	previewArtworks: string[];
	trackCount: number;
	durationSecs: number;
	createdAt: number;
	updatedAt: number;
}

export interface AutomaticPlaylistStatus {
	configured: boolean;
	message?: string;
}

export interface AutomaticPlaylistRequest {
	mode: 'mostPlayed' | 'criteria';
	genre?: string;
	mood?: string;
	yearFrom?: number;
	yearTo?: number;
	limit?: number;
}

export interface AutomaticPlaylistResult {
	automatic: true;
	name: string;
	tracks: Track[];
	message?: string;
}

export interface RecommendationStatus {
	configured: boolean;
	reachable: boolean;
	analyzing: boolean;
	refreshing: boolean;
	lastRefreshedAt: number | null;
	analyzedTracks: number;
	lastError: string | null;
}

export interface RecommendedPlaylistSummary {
	id: string;
	kind: string;
	title: string;
	subtitle: string;
	reason: string;
	source: 'audiomuse' | 'hybrid' | 'local' | string;
	generatedAt: number;
	trackCount: number;
	durationSecs: number;
	previewArtworks: string[];
}

export interface RecommendedPlaylistDetail extends RecommendedPlaylistSummary {
	tracks: Track[];
}

export interface RecommendationsResponse {
	status: RecommendationStatus;
	recommendedTracks: Track[];
	playlists: RecommendedPlaylistSummary[];
}

export interface PlaylistEntry {
	entryId: number;
	position: number;
	addedAt: number;
	track: Track;
}

export interface PlaylistDetail extends PlaylistSummary {
	tracks: PlaylistEntry[];
}

export interface TrackPlaylistMembership {
	id: number;
	name: string;
	trackCount: number;
	entryIds: number[];
}

export interface PlaylistQueueResult {
	playlist: {
		source: WebSearchSource;
		name: string;
		count: number;
		skippedCount?: number;
	};
	jobs: DownloadJob[];
}

export interface PlaylistQueueRequest {
	url: string;
	audioFormat?: string;
	autoMatch?: boolean;
	writeFileTags?: boolean;
	organizeFile?: boolean;
	playlistName?: string;
	tracks?: Array<{
		url: string;
		title?: string;
		artist?: string;
		thumbnailUrl?: string | null;
		downloader?: 'yt-dlp' | 'spotdl';
	}>;
	selectedUrls?: string[];
}

export interface PlaylistPreviewMeta {
	name: string;
	source: WebSearchSource;
	downloader: 'yt-dlp' | 'spotdl';
	url: string;
	thumbnailUrl: string | null;
	count: number;
	totalCount: number;
	truncated: boolean;
	/** False when Spotify fell back to the unauthenticated 100-track embed. */
	authenticated?: boolean;
}

export interface PlaylistPreviewTrack {
	index: number;
	url: string;
	title: string;
	artist: string;
	durationSecs: number | null;
	thumbnailUrl: string | null;
	source: WebSearchSource;
	downloader: 'yt-dlp' | 'spotdl';
	/** Optional 30-second audio preview clip (e.g. Spotify mp3 preview). */
	previewUrl?: string | null;
	existingTrackId?: number;
}

export interface PlaylistPreviewResponse {
	playlist: PlaylistPreviewMeta;
	tracks: PlaylistPreviewTrack[];
}

export interface RadioStation {
	id: number;
	name: string;
	url: string;
	genre: string | null;
	logoUrl: string | null;
	createdAt: number;
	lastPlayedAt: number | null;
	playCount: number;
}

export interface RadioMetadata {
	title: string | null;
	artist: string | null;
	streamTitle: string | null;
}

export interface RadioAddBody {
	url: string;
	name?: string;
	genre?: string;
	logoUrl?: string;
}

export interface RadioImportResult {
	stations: RadioStation[];
	imported: number;
	skipped: number;
}

export interface StatsTotals {
	plays: number;
	completedPlays: number;
	listenedSecs: number;
	uniqueTracks: number;
	uniqueArtists: number;
	uniqueAlbums: number;
	uniqueGenres?: number;
	activeDays?: number;
	avgDailySecs?: number;
}

export interface StatsTopTrack {
	trackId: number;
	title: string;
	artist: string;
	album: string;
	artworkUrl: string | null;
	plays: number;
	listenedSecs: number;
}

export interface StatsTopArtist {
	artist: string;
	artworkUrl?: string | null;
	plays: number;
	listenedSecs: number;
}

export interface StatsTopAlbum {
	album: string;
	albumArtist: string;
	artworkUrl: string | null;
	plays: number;
	listenedSecs: number;
}

export interface StatsTopGenre {
	genre: string;
	plays: number;
	listenedSecs: number;
	uniqueTracks: number;
	share: number;
}

export interface StatsTopDecade {
	decade: number;
	label: string;
	plays: number;
	listenedSecs: number;
	share: number;
}

export interface StatsTopMood {
	mood: string;
	plays: number;
	listenedSecs: number;
	share: number;
}

export interface WrappedSummary {
	personality: {
		title: string;
		description: string;
		badge: string;
	};
	minutesListened: number;
	totalHours: number;
	longestStreakDays: number;
	currentStreakDays: number;
	activeDays: number;
	avgDailySecs: number;
	completionRate: number;
	discoveryScore: number;
	funFact: string;
	peakHour?: { hour: number; plays: number; listenedSecs: number } | null;
	peakWeekday?: { weekday: number; plays: number; listenedSecs: number } | null;
	peakDay?: { date: string; plays: number; listenedSecs: number } | null;
	peakMonth?: { month: string; plays: number; listenedSecs: number } | null;
	topGenre?: StatsTopGenre | null;
	topDecade?: { decade: number; label: string; plays: number; share: number } | null;
	topMood?: { mood: string; plays: number; share: number } | null;
	topArtist?: (StatsTopArtist & { share: number }) | null;
	topTrack?: StatsTopTrack | null;
}

export interface StatsBucket {
	plays: number;
	listenedSecs: number;
	hour?: number;
	weekday?: number;
	date?: string;
	/** Present on `byMonth` buckets, e.g. "2025-01". */
	month?: string;
}

export interface RecentPlay {
	eventId: number;
	trackId: number;
	title: string;
	artist: string;
	album: string;
	artworkUrl: string | null;
	playedAt: number;
	source: string;
	listenedSecs: number;
	completed: boolean;
}

export interface Stats {
	range: StatsRange | 'custom';
	year?: number | null;
	from?: string | null;
	to?: string | null;
	availableYears?: number[];
	byMonth?: StatsBucket[];
	totals: StatsTotals;
	topTracks: StatsTopTrack[];
	topArtists: StatsTopArtist[];
	topAlbums: StatsTopAlbum[];
	topGenres?: StatsTopGenre[];
	topDecades?: StatsTopDecade[];
	topMoods?: StatsTopMood[];
	wrapped?: WrappedSummary;
	byHour: StatsBucket[];
	byWeekday: StatsBucket[];
	byDate: StatsBucket[];
	recentPlays: RecentPlay[];
}

export type StatsRange = '7d' | '30d' | '90d' | 'year' | 'all';

export interface StatsQuery {
	range?: StatsRange;
	year?: number | null;
	from?: string | null;
	to?: string | null;
	tzOffsetMinutes?: number;
}

export interface DuplicateTrack extends Track {
	recommendedKeep: boolean;
	qualityNotes: string[];
}

export interface DuplicateGroup {
	key?: string;
	id?: string;
	reason: string;
	keepTrackId?: number;
	suggestedDeleteIds?: number[];
	reclaimableBytes: number;
	tracks: DuplicateTrack[];
}

export interface DuplicatesResponse {
	groupCount?: number;
	duplicateTrackCount?: number;
	groups: DuplicateGroup[];
	suggestedDeleteIds?: number[];
	duplicateFiles?: number;
	reclaimableBytes?: number;
}

export interface LibraryStatus {
	libraryPath: string;
	libraryAvailable: boolean;
	libraryWritable: boolean;
	scanning: boolean;
	lastScan: ScanReport | null;
	tracks: number;
	unmatchedTracks: number;
	albums: number;
	artists: number;
	playlists: number;
	totalDurationSecs: number;
	totalSizeBytes: number;
	pendingArtwork: number;
	pendingLyrics: number;
	genres: string[];
	formats: string[];
	tags?: string[];
	libraryMode?: 'local' | 'smb';
	libraryError?: string | null;
}

export interface SmbConfigView {
	host: string;
	port: number;
	share: string;
	path: string;
	username: string;
	domain: string;
	guest: boolean;
	hasPassword: boolean;
	pollIntervalSecs: number;
}

export interface LibrarySource {
	mode: 'local' | 'smb';
	localPath: string;
	displayPath: string;
	available: boolean;
	writable: boolean;
	lastError: string | null;
	envConfigured: boolean;
	smb: SmbConfigView;
}

export interface LibrarySourceUpdate {
	mode: 'local' | 'smb';
	autoScan?: boolean;
	smb?: {
		host: string;
		port?: number;
		share: string;
		path?: string;
		username?: string;
		password?: string;
		clearPassword?: boolean;
		domain?: string;
		guest?: boolean;
		pollIntervalSecs?: number;
	};
}

export interface SmbShareItem {
	name: string;
	comment: string;
}

export interface SmbDirItem {
	name: string;
	path: string;
}

export interface SmbTestPayload {
	host: string;
	port?: number;
	share?: string;
	path?: string;
	username?: string;
	password?: string;
	domain?: string;
	guest?: boolean;
}

export interface SmbTestResult {
	ok: boolean;
	displayPath: string;
	writable: boolean;
	folderCount: number;
	audioCount: number;
	shares: SmbShareItem[];
	error: string | null;
}

export type SmbBrowseResult =
	| { kind: 'shares'; host: string; port: number; shares: SmbShareItem[] }
	| {
			kind: 'directory';
			host: string;
			port: number;
			share: string;
			path: string;
			parentPath: string | null;
			audioCount: number;
			directories: SmbDirItem[];
	  };

export interface ScanReport {
	added: number;
	updated: number;
	removed: number;
	unchanged: number;
	errors: number;
	total: number;
	libraryAvailable: boolean;
	finishedAt?: number;
}

export interface Settings {
	autoFetchArtwork: boolean;
	autoFetchLyrics: boolean;
	scrobbleThresholdSecs: number;
	autoRecognize: boolean;
	writeTagsToFiles: boolean;
	organizeTemplate: string;
	pruneEmptyDirs: boolean;
	downloadFormat: DownloadFormat;
	autoMatchDownloads: boolean;
	organizeDownloads: boolean;
	spotifyClientId: string;
	hasSpotifyClientSecret: boolean;
	spotifyClientSecret?: string;
}

export type DownloadFormat = 'mp3' | 'flac' | 'opus' | 'm4a' | 'ogg' | 'wav';

export interface Appearance {
	siteName: string;
	tagline: string;
	theme: 'dark' | 'light' | 'system';
	accentColor: string;
	uiOpacity: number;
	glassBlur: number;
	backgroundDim: number;
	nowPlayingOpacity: number;
	sidebarSide: 'left' | 'right';
	sidebarCollapsed: boolean;
	sidebarWidth: number;
	defaultView: 'grid' | 'list';
	backgroundUrl: string;
	bannerUrl: string;
	logoUrl: string;
	faviconUrl: string;
	publicBaseUrl: string;
}

export interface AppearanceExport {
	hitori: string;
	version: number;
	appearance: Appearance;
}

export interface UploadResult {
	kind: string;
	name: string;
	url: string;
	size: number;
}

export interface Device {
	id: string;
	name: string;
	kind: string;
	capabilities: string[];
	state: Record<string, unknown>;
	registeredAt: number;
	lastSeen: number;
	online: boolean;
}

export interface DevicesResponse {
	devices: Device[];
	onlineWindowSecs: number;
}

export interface CastReceiver {
	id?: string;
	name?: string;
	model?: string;
	[key: string]: unknown;
}

export interface PairedReceiver {
	id: string;
	name: string;
}

export interface CastDiscover {
	available: boolean;
	receivers: CastReceiver[];
	paired: PairedReceiver[];
	error?: string;
}

export interface CastStatus {
	paired?: PairedReceiver[];
	trackId?: number | null;
	[key: string]: unknown;
}

export interface CastCommandResult {
	disconnected?: boolean;
	receiver?: string;
	wasConnected?: boolean;
	/** Present when the receiver shutdown could not be confirmed. */
	warning?: string;
	[key: string]: unknown;
}

export interface SavedRoom {
	id: string;
	name: string;
	backgroundArtworkId: number | null;
	createdAt: number;
	updatedAt: number;
}

export interface SavedRoomArtwork {
	id: number;
	mime: string;
	createdAt: number;
	sampleTitle: string | null;
	sampleArtist: string | null;
}

/** Live room returned by create/start; savedRoomId is null for unsaved sessions. */
export interface ListeningRoomView {
	roomId: string;
	inviteCode: string;
	inviteExpiresAt: number;
	expiresAt: number;
	savedRoomId: string | null;
	backgroundArtworkId: number | null;
	state: { serverTime: number };
}

/** Guest DJ command accepted by the host room command queue. */
export type GuestControlAction =
	| 'play'
	| 'pause'
	| 'next'
	| 'previous'
	| 'seek'
	| 'playTrack'
	| 'queueTrack'
	| 'move';

export interface GuestControl {
	action: GuestControlAction;
	positionSecs?: number;
	trackId?: number;
	toIndex?: number;
}

export interface GuestControlReceipt {
	commandId: string;
	queuedAt: number;
}

export interface Provider {
	id: string;
	name: string;
	kind: 'library' | 'metadata' | 'lyrics' | 'search' | 'download' | 'acquisition' | 'downloader' | string;
	status: 'active' | 'unavailable' | 'planned' | string;
	capabilities: string[];
	enabled: boolean;
	configurable: boolean;
	version?: string | null;
	description: string;
}

export interface ProvidersResponse {
	downloadsEnabled: boolean;
	providers: Provider[];
}

export interface ToolProbe {
	available: boolean;
	command: string;
	version: string | null;
}

export interface AcquisitionTools {
	obscura: ToolProbe;
	ytdlp: ToolProbe;
	spotdl: ToolProbe;
	ffmpeg: ToolProbe;
	libraryWritable: boolean;
}

export type WebSearchSource = 'youtube' | 'spotify' | 'soundcloud';

export interface WebSearchResult {
	source: WebSearchSource;
	id: string;
	url: string;
	title: string;
	artist: string;
	album: string | null;
	durationSecs: number | null;
	thumbnailUrl: string | null;
	published: string | null;
	downloader: 'yt-dlp' | 'spotdl';
	explicit: boolean | null;
	kind?: 'track' | 'playlist';
	trackCount?: number | null;
}

export interface WebSearchResponse {
	query: string;
	sourcesUsed: string[];
	warnings: string[];
	results: WebSearchResult[];
}

export interface SpotifyHomeCard {
	id: string;
	url: string;
	title: string;
	subtitle: string;
	thumbnailUrl: string | null;
}

export interface SpotifyHomeSection {
	title: string;
	items: SpotifyHomeCard[];
}

export interface SpotifyHomeResponse {
	configured: boolean;
	authenticated: boolean;
	profileName: string | null;
	shortcuts: SpotifyHomeCard[];
	sections: SpotifyHomeSection[];
	cached: boolean;
	fetchedAt: number | null;
}

/** Guest room wallpaper descriptor from the room state. */
export interface GuestWallpaper {
	kind: 'upload' | 'external' | 'none';
	url?: string;
}

/** Discover search response for a trusted guest (older servers omit metadata). */
export interface GuestDiscoverResponse {
	query?: string;
	sourcesUsed?: string[];
	warnings?: string[];
	results: WebSearchResult[];
}

export interface GuestDownloadJob {
	id: string;
	status: DownloadStatus;
	title: string;
	error: string | null;
	trackId: number | null;
}

/** Guest lyrics for a track in the published room queue. */
export interface GuestLyrics {
	synced: string | null;
	plain: string | null;
	source: string | null;
}

export type DownloadStatus =
	| 'queued'
	| 'downloading'
	| 'importing'
	| 'matching'
	| 'completed'
	| 'failed';

export interface DownloadJob {
	id: string;
	source: WebSearchSource;
	downloader: 'yt-dlp' | 'spotdl';
	sourceUrl: string;
	sourceTitle: string;
	sourceArtist: string;
	sourceAlbum: string | null;
	thumbnailUrl: string | null;
	audioFormat: string;
	status: DownloadStatus;
	stageMessage: string;
	trackId: number | null;
	fileRelPath: string | null;
	extractedMeta: Record<string, unknown> | null;
	matchStatus: string | null;
	matchScore: number | null;
	matchProvider: string | null;
	error: string | null;
	createdAt: number;
	updatedAt: number;
	track: Track | null;
}

export interface DownloadsResponse {
	/** All active jobs plus recent finished jobs. */
	jobs: DownloadJob[];
	/** Optional server-side totals for the whole queue. */
	counts?: DownloadQueueCounts;
}

export interface DownloadQueueCounts {
	active?: number;
	queued?: number;
	finished?: number;
	total?: number;
}

export interface DownloadRequest {
	source: WebSearchSource;
	url: string;
	title: string;
	artist?: string;
	album?: string | null;
	thumbnailUrl?: string | null;
	downloader?: 'yt-dlp' | 'spotdl';
	audioFormat?: DownloadFormat;
	autoMatch?: boolean;
	writeFileTags?: boolean;
	organizeFile?: boolean;
}

export interface YouTubeCookieStatus {
	present: boolean;
	updatedAt: number | null;
	bytes: number | null;
	pairingToken: string;
}

export interface SpotifyCookieStatus {
	present: boolean;
	updatedAt: number | null;
	bytes: number | null;
	cookieCount: number;
	hasAuthCookie: boolean;
	pairingToken: string;
}

export interface RecognitionCandidate {
	provider: string;
	providerId: string;
	title: string;
	artist: string;
	albumArtist: string | null;
	album: string;
	releaseDate: string | null;
	year: number | null;
	trackNo: number | null;
	discNo: number | null;
	genre: string | null;
	durationSecs: number | null;
	artworkUrl: string | null;
	score: number;
	durationDiffSecs: number | null;
}

export interface RecognitionSearchResponse {
	query: string;
	providersUsed: string[];
	warnings: string[];
	candidates: RecognitionCandidate[];
	directLookup?: boolean;
}

export interface RecognizeTrackResult {
	status: 'matched' | 'needs_review' | 'unmatched' | string;
	applied: boolean;
	best: RecognitionCandidate | null;
	candidates: RecognitionCandidate[];
	warnings: string[];
	track: Track;
}

export interface MatchTrackResult {
	track: Track;
	artworkApplied: boolean;
	lyricsFound: boolean;
	fileTagsWritten: boolean;
	movedTo: string | null;
	warnings: string[];
}

export interface AutoRecognitionStatus {
	running: boolean;
	processed: number;
	total: number;
	matched: number;
	needsReview: number;
	failed: number;
}

export interface AutoRecognitionStart {
	started: boolean;
	status: AutoRecognitionStatus;
}

export interface OrganizePreview {
	trackId: number;
	fromRelPath: string;
	toRelPath: string;
	unchanged: boolean;
	collision: boolean;
	writable: boolean;
	sidecars: string[];
}

export interface OrganizeResult {
	moved: boolean;
	fromRelPath: string;
	toRelPath: string;
	sidecarsMoved: string[];
	track: Track;
}

export interface BatchOrganizeItem {
	trackId: number;
	fromRelPath?: string;
	toRelPath?: string;
	unchanged?: boolean;
	collision?: boolean;
	moved?: boolean;
	sidecars?: string[];
	sidecarsMoved?: string[];
	error?: string | null;
}

export interface BatchOrganizeResult {
	dryRun: boolean;
	writable: boolean;
	items: BatchOrganizeItem[];
	movedCount: number;
	unchangedCount: number;
	collisionCount: number;
	errorCount: number;
}

export interface TrackPatchBody {
	title?: string;
	artist?: string;
	albumArtist?: string;
	album?: string;
	releaseDate?: string | null;
	year?: number | null;
	trackNo?: number | null;
	discNo?: number | null;
	genre?: string | null;
	tags?: string[];
	lyricsSynced?: string | null;
	lyricsPlain?: string | null;
	metadataLocked?: boolean;
	writeFileTags?: boolean;
}

export interface TrackPatchResult {
	track: Track;
	fileTagsWritten: boolean;
	warning?: string;
}

export interface DeleteTrackResponse {
	deleted: boolean;
	id: number;
	fileDeleted: boolean;
	path: string;
}

export interface BatchDeleteFailure {
	id: number;
	error: string;
}

export interface BatchDeleteTracksResponse {
	deletedIds: number[];
	deletedCount: number;
	notFoundIds: number[];
	failed: BatchDeleteFailure[];
}

export interface ArtworkMutationResult {
	track: Track;
	updatedTracks?: number;
	artworkUrl?: string | null;
	fileTagsWritten?: boolean;
}

export interface MediaBridgeClient {
	id: string;
	name: string;
	url: string;
	source: 'settings' | 'environment';
}

export interface MediaBridgeStatus {
	error?: string;
	configured: boolean;
	available: boolean;
	name: string | null;
	playback: {
		trackId: number | null;
		playbackId: string;
		state: 'playing' | 'paused' | 'loading' | 'finished' | 'idle' | 'error' | 'unrelated';
		position: number;
		duration: number;
	} | null;
}

export class ApiError extends Error {
	status: number;
	constructor(message: string, status: number) {
		super(message);
		this.name = 'ApiError';
		this.status = status;
	}
}

export const SESSION_UNAUTHORIZED_EVENT = 'hitori:session-unauthorized';

type Body = unknown;

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
	let response: Response;
	let sessionRequest = false;
	try {
		const url = typeof window === 'undefined' ? null : new URL(path, window.location.href);
		const sameOrigin = url !== null && url.origin === window.location.origin;
		const method = (init.method ?? 'GET').toUpperCase();
		const headers = new Headers(init.headers);
		if (sameOrigin && !['GET', 'HEAD', 'OPTIONS', 'TRACE'].includes(method)) {
			headers.set('X-Hitori-CSRF', '1');
		}
		sessionRequest = sameOrigin && url.pathname.startsWith('/api/') &&
			!/^\/api\/(?:auth(?:\/|$)|listening\/(?:guest|join)(?:\/|$))/.test(url.pathname) &&
			init.credentials !== 'omit' && !headers.has('Authorization');
		response = await fetch(path, { cache: 'no-store', ...init, headers });
	} catch (cause) {
		throw new ApiError(
			cause instanceof Error ? `Cannot reach the Hitori server: ${cause.message}` : 'Cannot reach the Hitori server',
			0
		);
	}
	let payload: unknown = null;
	const text = await response.text();
	if (text) {
		try {
			payload = JSON.parse(text);
		} catch {
			payload = text;
		}
	}
	if (!response.ok) {
		if (response.status === 401 && sessionRequest && !response.redirected) {
			window.dispatchEvent(new Event(SESSION_UNAUTHORIZED_EVENT));
		}
		const message =
			payload && typeof payload === 'object' && 'error' in payload
				? String((payload as { error: unknown }).error)
				: `Request failed (${response.status})`;
		throw new ApiError(message, response.status);
	}
	return payload as T;
}

function jsonBody(method: string, body: Body, headers: Record<string, string> = {}): RequestInit {
	return {
		method,
		headers: { 'Content-Type': 'application/json', ...headers },
		body: JSON.stringify(body ?? {})
	};
}

function mediaBridgePath(action: string, clientId?: string) {
	return '/api/mediabridge/' + action + (clientId === undefined ? '' : '?clientId=' + encodeURIComponent(clientId));
}

function cookieTokenHeaders(pairingToken: string): Record<string, string> {
	return { 'X-Hitori-Cookie-Token': pairingToken };
}

function query(params: Record<string, string | number | boolean | null | undefined>): string {
	const search = new URLSearchParams();
	for (const [key, value] of Object.entries(params)) {
		if (value === null || value === undefined || value === '') continue;
		search.set(key, String(value));
	}
	const s = search.toString();
	return s ? `?${s}` : '';
}

export interface TrackQuery {
	q?: string;
	artist?: string;
	album?: string;
	albumArtist?: string;
	genre?: string;
	format?: string;
	tag?: string;
	folder?: string;
	sort?: string;
	limit?: number;
	offset?: number;
}

// Saved-room writes return either the room object or { room } while the API
// settles; accept both so the host controls do not break between builds.
function savedRoomFrom(payload: SavedRoom | { room: SavedRoom }): SavedRoom {
	return 'room' in payload ? payload.room : payload;
}

export const api = {
	health: () => request<Health>('/api/health'),

	library: () => request<LibraryStatus>('/api/library'),
	librarySource: () => request<LibrarySource>('/api/library/source'),
	saveLibrarySource: (payload: LibrarySourceUpdate) =>
		request<LibrarySource>('/api/library/source', jsonBody('PUT', payload)),
	testSmb: (payload: SmbTestPayload) =>
		request<SmbTestResult>('/api/library/smb/test', jsonBody('POST', payload)),
	browseSmb: (payload: SmbTestPayload) =>
		request<SmbBrowseResult>('/api/library/smb/browse', jsonBody('POST', payload)),
	scanLibrary: (wait = false) =>
		request<ScanReport | { started: boolean; scanning: boolean }>(`/api/library/scan${wait ? '?wait=true' : ''}`, {
			method: 'POST'
		}),
	enrichMetadata: () => request<{ started: boolean }>('/api/metadata/enrich', { method: 'POST' }),

	tracks: (params: TrackQuery = {}, signal?: AbortSignal) => {
		const { folder, ...rest } = params;
		const base = query(rest);
		const folderPart = folder !== undefined ? `${base ? '&' : '?'}folder=${encodeURIComponent(folder)}` : '';
		return request<TrackList>(`/api/tracks${base}${folderPart}`, { signal });
	},
	track: (id: number) => request<Track>(`/api/tracks/${id}`),
	lyrics: (id: number) => request<Lyrics>(`/api/tracks/${id}/lyrics`),
	setLyrics: (id: number, text: string) =>
		request<Lyrics>(`/api/tracks/${id}/lyrics`, jsonBody('PUT', { text })),
	applyLyrics: (
		id: number,
		payload: { synced?: string | null; plain?: string | null; source?: string }
	) => request<Lyrics>(`/api/tracks/${id}/lyrics`, jsonBody('PUT', payload)),
	searchLyrics: (q: string, source: 'all' | 'lrclib' | 'netease' | 'lyricsify' = 'all') =>
		request<{ results: LyricsSearchResult[] }>(
			`/api/lyrics/search?q=${encodeURIComponent(q)}&source=${encodeURIComponent(source)}`
		),
	refreshLyrics: (
		id: number,
		source: 'auto' | 'lrclib' | 'netease' | 'lyricsify' | 'spotify' = 'auto'
	) =>
		request<{ found: boolean; source?: string | null; track: Track }>(
			`/api/tracks/${id}/refresh/lyrics?source=${encodeURIComponent(source)}`,
			{ method: 'POST' }
		),
	romaji: (text: string) =>
		request<{ text: string }>('/api/lyrics/romaji', jsonBody('POST', { text })),
	translateLyrics: (text: string, trackId?: number) =>
		request<{ text: string; detectedLang?: string | null; cached?: boolean }>(
			'/api/lyrics/translate',
			jsonBody('POST', { text, trackId })
		),
	refreshArtwork: (id: number) =>
		request<{ found: boolean; track: Track }>(`/api/tracks/${id}/refresh/artwork`, { method: 'POST' }),
	updateTrack: (id: number, body: TrackPatchBody) =>
		request<TrackPatchResult>(`/api/tracks/${id}`, jsonBody('PATCH', body)),
	deleteTrack: (id: number) =>
		request<DeleteTrackResponse>(`/api/tracks/${id}`, { method: 'DELETE' }),
	batchDeleteTracks: (trackIds: number[]) =>
		request<BatchDeleteTracksResponse>('/api/tracks/delete/batch', jsonBody('POST', { trackIds })),

	/** Library-wide tag vocabulary, most used first. Tolerates `TagCount[]` payloads. */
	tags: async () => {
		const payload = await request<{ tags?: TagCount[] } | TagCount[]>('/api/tags');
		return { tags: Array.isArray(payload) ? payload : (payload.tags ?? []) };
	},
	setTrackTags: (id: number, tags: string[]) =>
		request<{ track: Track }>(`/api/tracks/${id}/tags`, jsonBody('PUT', { tags })),
	batchTrackTags: (payload: { trackIds: number[]; add?: string[]; remove?: string[] }) =>
		request<{ updated?: number }>('/api/tracks/tags/batch', jsonBody('POST', payload)),
	uploadTrackArtwork: async (
		id: number,
		image: File | { url: string },
		options: { scope?: 'track' | 'album'; writeFileTags?: boolean } = {}
	) => {
		const suffix = query({
			scope: options.scope ?? 'track',
			writeFileTags: options.writeFileTags ?? false
		});
		if (image instanceof File) {
			const form = new FormData();
			form.append('file', image, image.name);
			return request<ArtworkMutationResult>(`/api/tracks/${id}/artwork${suffix}`, {
				method: 'POST',
				body: form
			});
		}
		return request<ArtworkMutationResult>(
			`/api/tracks/${id}/artwork${suffix}`,
			jsonBody('POST', image)
		);
	},
	deleteTrackArtwork: (id: number, options: { scope?: 'track' | 'album' } = {}) =>
		request<ArtworkMutationResult>(
			`/api/tracks/${id}/artwork${query({ scope: options.scope ?? 'track' })}`,
			{ method: 'DELETE' }
		),

	recognitionSearch: (params: {
		q?: string;
		title?: string;
		artist?: string;
		album?: string;
		providers?: string[];
		trackId?: number;
	}) =>
		request<RecognitionSearchResponse>(
			`/api/recognition/search${query({
				...params,
				providers: params.providers?.length ? params.providers.join(',') : undefined
			})}`
		),
	recognitionLookup: (params: { url: string; trackId?: number }) =>
		request<RecognitionSearchResponse>(`/api/recognition/lookup${query(params)}`),
	recognizeTrack: (
		id: number,
		body: {
			providers?: string[];
			applyIfConfident?: boolean;
			minConfidence?: number;
			writeFileTags?: boolean;
			organizeFile?: boolean;
		} = {}
	) => request<RecognizeTrackResult>(`/api/tracks/${id}/recognize`, jsonBody('POST', body)),
	matchTrack: (
		id: number,
		body: {
			candidate: RecognitionCandidate;
			applyMetadata?: boolean;
			applyArtwork?: boolean;
			fetchLyrics?: boolean;
			writeFileTags?: boolean;
			organizeFile?: boolean;
			lockMetadata?: boolean;
		}
	) => request<MatchTrackResult>(`/api/tracks/${id}/match`, jsonBody('POST', body)),
	autoRecognize: (
		body: {
			minConfidence?: number;
			writeFileTags?: boolean;
			organizeFile?: boolean;
			trackIds?: number[];
		} = {}
	) => request<AutoRecognitionStart>('/api/recognition/auto', jsonBody('POST', body)),
	recognitionStatus: () => request<AutoRecognitionStatus>('/api/recognition/status'),
	cancelRecognition: () =>
		request<{ cancelling: boolean }>('/api/recognition/cancel', { method: 'POST' }),

	organizePreview: (
		id: number,
		body: {
			template?: string;
			targetFolder?: string;
			fileName?: string;
			pruneEmptyDirs?: boolean;
		} = {}
	) => request<OrganizePreview>(`/api/tracks/${id}/organize/preview`, jsonBody('POST', body)),
	organizeTrack: (
		id: number,
		body: {
			template?: string;
			targetFolder?: string;
			fileName?: string;
			pruneEmptyDirs?: boolean;
		} = {}
	) => request<OrganizeResult>(`/api/tracks/${id}/organize`, jsonBody('POST', body)),
	organizeBatch: (body: {
		trackIds: number[];
		template?: string;
		targetFolder?: string;
		dryRun?: boolean;
		pruneEmptyDirs?: boolean;
	}) => request<BatchOrganizeResult>('/api/tracks/organize/batch', jsonBody('POST', body)),

	albums: (params: { q?: string; sort?: string } = {}, signal?: AbortSignal) =>
		request<{ albums: Album[] }>(`/api/albums${query(params)}`, { signal }),
	artists: (params: { q?: string; sort?: string } = {}, signal?: AbortSignal) =>
		request<{ artists: Artist[] }>(`/api/artists${query(params)}`, { signal }),
	folders: (signal?: AbortSignal) => request<{ folders: Folder[] }>('/api/folders', { signal }),

	playlists: () => request<{ playlists: PlaylistSummary[] }>('/api/playlists'),
	trackPlaylists: (trackId: number) =>
		request<{ trackId: number; playlists: TrackPlaylistMembership[] }>(`/api/tracks/${trackId}/playlists`),
	saveForLater: (trackId: number) =>
		request<{ trackId: number; playlistId: number; playlistName: string; saved: boolean }>(
			`/api/tracks/${trackId}/save-for-later`,
			{ method: 'POST' }
		),
	playlist: (id: number) => request<PlaylistDetail>(`/api/playlists/${id}`),
	automaticPlaylistStatus: () => request<AutomaticPlaylistStatus>('/api/automatic-playlists/status'),
	generateAutomaticPlaylist: (body: AutomaticPlaylistRequest) =>
		request<AutomaticPlaylistResult>('/api/automatic-playlists/generate', jsonBody('POST', body)),
	recommendations: () => request<RecommendationsResponse>('/api/recommendations'),
	recommendationPlaylist: (id: string) =>
		request<RecommendedPlaylistDetail>(`/api/recommendations/playlists/${encodeURIComponent(id)}`),
	saveRecommendationPlaylist: (id: string) =>
		request<PlaylistDetail>(`/api/recommendations/playlists/${encodeURIComponent(id)}/save`, {
			method: 'POST'
		}),
	refreshRecommendations: () =>
		request<{ ok: boolean; refreshing: boolean; configured: boolean; reachable: boolean; analyzing: boolean }>(
			'/api/recommendations/refresh',
			{ method: 'POST' }
		),
	createPlaylist: (body: { name: string; description?: string; coverUrl?: string; trackIds?: number[] }) =>
		request<PlaylistDetail>('/api/playlists', jsonBody('POST', body)),
	updatePlaylist: (
		id: number,
		body: { name?: string; description?: string; coverUrl?: string | null }
	) => request<PlaylistDetail>(`/api/playlists/${id}`, jsonBody('PATCH', body)),
	deletePlaylist: (id: number) =>
		request<{ deleted: boolean; id: number }>(`/api/playlists/${id}`, { method: 'DELETE' }),
	addPlaylistTracks: (id: number, trackIds: number[]) =>
		request<PlaylistDetail>(`/api/playlists/${id}/tracks`, jsonBody('POST', { trackIds })),
	removePlaylistEntry: (id: number, entryId: number) =>
		request<PlaylistDetail>(`/api/playlists/${id}/tracks/${entryId}`, { method: 'DELETE' }),
	reorderPlaylist: (id: number, entryIds: number[]) =>
		request<PlaylistDetail>(`/api/playlists/${id}/reorder`, jsonBody('PUT', { entryIds })),

	radioStations: () => request<{ stations: RadioStation[] }>('/api/radio'),
	addRadioStation: (body: RadioAddBody) =>
		request<{ station: RadioStation }>('/api/radio', jsonBody('POST', body)),
	importRadioPlaylist: (url: string) =>
		request<RadioImportResult>('/api/radio/import', jsonBody('POST', { url })),
	updateRadioStation: (
		id: number,
		body: { name?: string; genre?: string | null; logoUrl?: string | null }
	) => request<{ station: RadioStation }>(`/api/radio/${id}`, jsonBody('PATCH', body)),
	deleteRadioStation: (id: number) =>
		request<{ deleted: boolean; id: number }>(`/api/radio/${id}`, { method: 'DELETE' }),
	markRadioPlayed: (id: number) =>
		request<{ station: RadioStation }>(`/api/radio/${id}/played`, { method: 'POST' }),
	radioMetadata: (id: number) => request<RadioMetadata>(`/api/radio/${id}/metadata`),

	postPlay: (body: {
		trackId: number;
		source?: string;
		listenedSecs: number;
		completed: boolean;
		tzOffsetMinutes?: number;
	}) => request<{ ok: boolean; eventId: number }>('/api/stats/play', jsonBody('POST', body)),
	stats: (options: StatsRange | StatsQuery, tzOffsetMinutes?: number) => {
		const opts: StatsQuery =
			typeof options === 'string' ? { range: options, tzOffsetMinutes } : options;
		return request<Stats>(
			`/api/stats${query({
				range: opts.range,
				year: opts.year ?? undefined,
				from: opts.from ?? undefined,
				to: opts.to ?? undefined,
				tzOffsetMinutes: opts.tzOffsetMinutes
			})}`
		);
	},
	duplicates: () => request<DuplicatesResponse>('/api/library/duplicates'),

	appearance: () => request<Appearance>('/api/appearance'),
	saveAppearance: (patch: Partial<Appearance>) =>
		request<Appearance>('/api/appearance', jsonBody('PUT', patch)),
	resetAppearance: () => request<Appearance>('/api/appearance/reset', { method: 'POST' }),
	exportAppearance: () => request<AppearanceExport>('/api/appearance/export'),
	importAppearance: (body: unknown) =>
		request<Appearance>('/api/appearance/import', jsonBody('POST', body)),

	upload: async (
		kind: 'background' | 'banner' | 'logo' | 'favicon' | 'playlist' | 'radio',
		file: File
	) => {
		const form = new FormData();
		form.append('file', file, file.name);
		return request<UploadResult>(`/api/uploads/${kind}`, { method: 'POST', body: form });
	},

	settings: () => request<Settings>('/api/settings'),
	saveSettings: (patch: Partial<Settings>) =>
		request<Settings>('/api/settings', jsonBody('PUT', patch)),

	devices: () => request<DevicesResponse>('/api/devices'),
	deviceCommand: (id: string, body: { type: string; [key: string]: unknown }) =>
		request<{ queued: boolean; commandId: number }>(
			`/api/devices/${encodeURIComponent(id)}/command`,
			jsonBody('POST', body)
		),

	mediaBridgeStatus: (clientId?: string) => request<MediaBridgeStatus>(mediaBridgePath('status', clientId)),
	mediaBridgePlay: (body: { trackId: number; position?: number; autoplay?: boolean }, clientId?: string) =>
		request<{ playbackId: string }>(mediaBridgePath('play', clientId), jsonBody('POST', body)),
	mediaBridgeCommand: (command: 'pause' | 'resume' | 'seek' | 'volume' | 'stop', value?: number, playbackId?: string, clientId?: string) =>
		request<unknown>(mediaBridgePath('command', clientId), jsonBody('POST', { command, value, playbackId })),
	mediaBridgeClients: () => request<{ clients: MediaBridgeClient[] }>('/api/mediabridge/clients'),
	createMediaBridgeClient: (body: { name: string; url: string }) =>
		request<MediaBridgeClient>('/api/mediabridge/clients', jsonBody('POST', body)),
	updateMediaBridgeClient: (id: string, body: { name: string; url: string }) =>
		request<unknown>('/api/mediabridge/clients/' + encodeURIComponent(id), jsonBody('PUT', body)),
	deleteMediaBridgeClient: (id: string) =>
		request<unknown>('/api/mediabridge/clients/' + encodeURIComponent(id), { method: 'DELETE' }),
	discoverCast: () => request<CastDiscover>('/api/cast/discover'),
	pairCast: (receiver: string) =>
		request<{ ready: boolean; id: string; name: string; paired: PairedReceiver[] }>(
			'/api/cast/pair',
			jsonBody('POST', { receiver })
		),
	unpairCast: (receiver: string) =>
		request<{ disconnected: boolean; warning?: string; paired: PairedReceiver[] }>(
			'/api/cast/unpair',
			jsonBody('POST', { receiver })
		),
	castStatus: (receiver: string) =>
		request<CastStatus>(`/api/cast/status${query({ receiver })}`),
	castPlay: (body: { receiver: string; trackId: number; position?: number; paused?: boolean }) =>
		request<{ accepted: boolean; trackId: number; url: string; contentType: string }>(
			'/api/cast/play',
			jsonBody('POST', body)
		),
	castCommand: (body: {
		receiver: string;
		command: 'play' | 'pause' | 'seek' | 'volume' | 'stop' | 'disconnect';
		value?: number;
	}) => request<CastCommandResult>('/api/cast/command', jsonBody('POST', body)),

	savedListeningRooms: () => request<{ rooms: SavedRoom[] }>('/api/listening/saved-rooms'),
	createSavedListeningRoom: async (body: { name: string; backgroundArtworkId?: number | null }) =>
		savedRoomFrom(
			await request<SavedRoom | { room: SavedRoom }>(
				'/api/listening/saved-rooms',
				jsonBody('POST', body)
			)
		),
	updateSavedListeningRoom: async (
		id: string,
		body: { name?: string; backgroundArtworkId?: number | null }
	) =>
		savedRoomFrom(
			await request<SavedRoom | { room: SavedRoom }>(
				`/api/listening/saved-rooms/${encodeURIComponent(id)}`,
				jsonBody('PATCH', body)
			)
		),
	deleteSavedListeningRoom: (id: string) =>
		request<void>(`/api/listening/saved-rooms/${encodeURIComponent(id)}`, { method: 'DELETE' }),
	startSavedListeningRoom: (id: string) =>
		request<ListeningRoomView>(
			`/api/listening/saved-rooms/${encodeURIComponent(id)}/start`,
			{ method: 'POST' }
		),
	savedListeningArtwork: () =>
		request<{ artworks: SavedRoomArtwork[] }>('/api/listening/saved-rooms/artwork'),

	providers: () => request<ProvidersResponse>('/api/providers'),
	setProvider: (id: string, enabled: boolean) =>
		request<{ provider: Provider; downloadsEnabled: boolean; providers: Provider[] }>(
			`/api/providers/${encodeURIComponent(id)}`,
			jsonBody('PUT', { enabled })
		),

	acquisitionTools: () => request<AcquisitionTools>('/api/acquisition/tools'),
	webSearch: (params: {
		q: string;
		sources?: WebSearchSource[];
		type?: 'tracks' | 'playlists';
	}) =>
		request<WebSearchResponse>(
			`/api/web-search${query({
				q: params.q,
				sources: params.sources?.length ? params.sources.join(',') : undefined,
				type: params.type
			})}`
		),
	spotifyHome: (refresh = false) =>
		request<SpotifyHomeResponse>(`/api/discover/spotify-home${refresh ? '?refresh=1' : ''}`),
	downloads: () => request<DownloadsResponse>('/api/downloads'),
	download: (body: DownloadRequest) => request<{ job: DownloadJob }>('/api/downloads', jsonBody('POST', body)),
	previewPlaylist: (url: string) =>
		request<PlaylistPreviewResponse>(
			'/api/downloads/playlist/preview',
			jsonBody('POST', { url })
		),
	queuePlaylist: (body: PlaylistQueueRequest) =>
		request<PlaylistQueueResult>('/api/downloads/playlist', jsonBody('POST', body)),
	getDownload: (id: string) =>
		request<{ job: DownloadJob }>(`/api/downloads/${encodeURIComponent(id)}`),
	dismissDownload: (id: string) =>
		request<{ deleted: boolean; id: string }>(`/api/downloads/${encodeURIComponent(id)}`, {
			method: 'DELETE'
		}),
	cancelQueuedDownloads: () =>
		request<{ cancelled: number }>('/api/downloads/cancel-queued', { method: 'POST' }),
	youtubeCookies: () => request<YouTubeCookieStatus>('/api/downloads/cookies'),
	saveYouTubeCookies: (content: string, pairingToken: string) =>
		request<YouTubeCookieStatus>(
			'/api/downloads/cookies',
			jsonBody('PUT', { content }, cookieTokenHeaders(pairingToken))
		),
	removeYouTubeCookies: (pairingToken: string) =>
		request<YouTubeCookieStatus>('/api/downloads/cookies', {
			method: 'DELETE',
			headers: cookieTokenHeaders(pairingToken)
		}),
	spotifyCookies: () => request<SpotifyCookieStatus>('/api/downloads/spotify-cookies'),
	saveSpotifyCookies: (content: string, pairingToken: string) =>
		request<SpotifyCookieStatus>(
			'/api/downloads/spotify-cookies',
			jsonBody('PUT', { content }, cookieTokenHeaders(pairingToken))
		),
	removeSpotifyCookies: (pairingToken: string) =>
		request<SpotifyCookieStatus>('/api/downloads/spotify-cookies', {
			method: 'DELETE',
			headers: cookieTokenHeaders(pairingToken)
		})
};
