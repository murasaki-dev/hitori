<script lang="ts">
	import { onMount } from 'svelte';
	import {
		BarChart3,
		Bookmark,
		ChevronLeft,
		ChevronRight,
		Clock,
		Compass,
		Disc3,
		Flame,
		MoreHorizontal,
		Music2,
		Pencil,
		Play,
		Sparkles,
		Tag,
		Users,
		X
	} from 'lucide-svelte';
	import {
		api,
		type Stats,
		type StatsBucket,
		type StatsRange,
		type StatsTopAlbum,
		type StatsTopArtist,
		type StatsTopGenre,
		type StatsTopTrack
	} from '$lib/stores/api';
	import { player } from '$lib/stores/player.svelte';
	import { libraryStore } from '$lib/stores/library.svelte';
	import { ui } from '$lib/stores/ui.svelte';
	import { toast } from '$lib/stores/toast.svelte';
	import { formatCount, formatDurationLong, timeAgo } from '$lib/format';
	import Cover from '$lib/components/Cover.svelte';

	const ranges: { value: StatsRange; label: string }[] = [
		{ value: '7d', label: '7 days' },
		{ value: '30d', label: '30 days' },
		{ value: '90d', label: '90 days' },
		{ value: 'all', label: 'All time' }
	];

	const weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
	const genrePalette = ['#b6a0ff', '#7dd3fc', '#f472b6', '#34d399', '#fbbf24', '#fb7185', '#a78bfa', '#38bdf8'];

	let range = $state<StatsRange>('30d');
	let year = $state<number | null>(null);
	let from = $state('');
	let to = $state('');
	let availableYears = $state<number[]>([]);
	let stats = $state<Stats | null>(null);
	let loading = $state(true);
	let error = $state('');
	let lastDataVersion = ui.dataVersion;

	$effect(() => {
		const version = ui.dataVersion;
		if (version === lastDataVersion) return;
		lastDataVersion = version;
		if (!loading) void load();
	});

	async function openEditById(trackId: number) {
		try {
			const track = await api.track(trackId);
			ui.openEdit(track);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not load track details');
		}
	}

	async function openMenuById(trackId: number, event: MouseEvent) {
		event.preventDefault();
		event.stopPropagation();
		try {
			const track = await api.track(trackId);
			ui.openTrackMenu(track, event, { onchanged: () => void load() });
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not load track details');
		}
	}

	async function saveForLaterById(trackId: number) {
		try {
			const res = await api.saveForLater(trackId);
			void libraryStore.refreshPlaylists();
			if (res.saved) {
				toast.success(`Saved to "${res.playlistName}"`);
			} else {
				toast.push(`Removed from "${res.playlistName}"`);
			}
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not update Saved for Later');
		}
	}

	let wrappedOpen = $state(false);
	let wrappedSlide = $state(0);
	const WRAPPED_SLIDES = 5;

	const maxTrackPlays = $derived(Math.max(1, ...(stats?.topTracks.map((row) => row.plays) ?? [0])));
	const maxArtistPlays = $derived(Math.max(1, ...(stats?.topArtists.map((row) => row.plays) ?? [0])));
	const maxAlbumPlays = $derived(Math.max(1, ...(stats?.topAlbums.map((row) => row.plays) ?? [0])));
	const maxGenrePlays = $derived(Math.max(1, ...(stats?.topGenres?.map((row) => row.plays) ?? [0])));
	const maxHourPlays = $derived(Math.max(1, ...(stats?.byHour.map((bucket) => bucket.plays) ?? [0])));
	const maxWeekdayPlays = $derived(
		Math.max(1, ...(stats?.byWeekday.map((bucket) => bucket.plays) ?? [0]))
	);
	const maxMonthPlays = $derived(Math.max(1, ...(stats?.byMonth?.map((bucket) => bucket.plays) ?? [0])));
	const customActive = $derived(Boolean(from && to));

	const wrappedTitle = $derived.by(() => {
		if (year) return `${year} Wrapped`;
		if (customActive) return `${from} to ${to}`;
		if (range === 'all') return 'All-Time Wrapped';
		if (range === '7d') return '7-Day Wrapped';
		if (range === '90d') return '90-Day Wrapped';
		return '30-Day Wrapped';
	});

	onMount(() => {
		const params = new URLSearchParams(location.search);
		const yearParam = Number(params.get('year'));
		if (Number.isFinite(yearParam) && yearParam > 0) year = yearParam;
		const fromParam = params.get('from');
		const toParam = params.get('to');
		if (fromParam && toParam) {
			from = fromParam;
			to = toParam;
		}
		const rangeParam = params.get('range') as StatsRange | null;
		if (rangeParam && ranges.some((option) => option.value === rangeParam)) range = rangeParam;
		if (year || (from && to)) range = 'all';
		void load();
	});

	function handleWindowKeydown(event: KeyboardEvent) {
		if (!wrappedOpen) return;
		if (event.key === 'Escape') {
			wrappedOpen = false;
		} else if (event.key === 'ArrowRight') {
			wrappedSlide = (wrappedSlide + 1) % WRAPPED_SLIDES;
		} else if (event.key === 'ArrowLeft') {
			wrappedSlide = (wrappedSlide - 1 + WRAPPED_SLIDES) % WRAPPED_SLIDES;
		}
	}

	async function load() {
		loading = true;
		error = '';
		try {
			stats = await api.stats({
				range: year || customActive ? undefined : range,
				year,
				from: from || null,
				to: to || null,
				tzOffsetMinutes: new Date().getTimezoneOffset()
			});
			if (stats.availableYears?.length) availableYears = stats.availableYears;
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'Could not load listening statistics';
		} finally {
			loading = false;
		}
	}

	function syncUrl() {
		const params = new URLSearchParams();
		if (customActive) {
			params.set('from', from);
			params.set('to', to);
		} else if (year) {
			params.set('year', String(year));
		} else {
			params.set('range', range);
		}
		history.replaceState(null, '', `/stats?${params.toString()}`);
	}

	function selectRange(next: StatsRange) {
		range = next;
		year = null;
		from = '';
		to = '';
		syncUrl();
		void load();
	}

	function selectYear(value: number | null) {
		year = value;
		from = '';
		to = '';
		if (value) range = 'all';
		syncUrl();
		void load();
	}

	function applyCustomRange() {
		if (!from || !to || from > to) return;
		year = null;
		range = 'all';
		syncUrl();
		void load();
	}

	function clearTimeframe() {
		year = null;
		from = '';
		to = '';
		range = 'all';
		syncUrl();
		void load();
	}

	function monthLabel(value?: string) {
		if (!value) return '';
		const [yearPart, monthPart] = value.split('-');
		const month = Number(monthPart);
		if (!month) return value;
		return `${new Date(2000, month - 1, 1).toLocaleString(undefined, { month: 'short' })} '${String(yearPart).slice(2)}`;
	}

	function formatHour(hour: number) {
		const h = ((hour % 24) + 24) % 24;
		const suffix = h >= 12 ? 'PM' : 'AM';
		const h12 = h % 12 === 0 ? 12 : h % 12;
		return `${h12}:00 ${suffix}`;
	}

	function pct(value: number) {
		return `${Math.round(Math.max(0, Math.min(1, value)) * 100)}%`;
	}

	async function playTrack(row: StatsTopTrack) {
		try {
			const track = await api.track(row.trackId);
			await player.playTracks([track], 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this track');
		}
	}

	async function playArtist(row: StatsTopArtist) {
		try {
			const result = await api.tracks({ artist: row.artist, sort: 'plays_desc', limit: 100 });
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this artist');
		}
	}

	async function playAlbum(row: StatsTopAlbum) {
		try {
			const result = await api.tracks({
				album: row.album,
				albumArtist: row.albumArtist,
				sort: 'default',
				limit: 500
			});
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this album');
		}
	}

	async function playGenre(row: StatsTopGenre) {
		try {
			const result = await api.tracks({ genre: row.genre, sort: 'plays_desc', limit: 100 });
			if (result.tracks.length) await player.playTracks(result.tracks, 0);
		} catch (caught) {
			toast.error(caught instanceof Error ? caught.message : 'Could not play this genre');
		}
	}

	function barPercent(bucket: StatsBucket, max: number) {
		return `${Math.max(0, (bucket.plays / max) * 100)}%`;
	}

	function hourLabel(hour: number) {
		return hour % 6 === 0 || hour === 23 ? String(hour).padStart(2, '0') : '';
	}

	function playAtLabel(ts: number) {
		return new Date(ts * 1000).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
	}

	function playCountLabel(count: number) {
		return `${formatCount(count)} ${count === 1 ? 'play' : 'plays'}`;
	}

	function playWord(count: number) {
		return count === 1 ? 'play' : 'plays';
	}
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="pagetitle">
	<h1>Stats & Wrapped</h1>
	<p>Your listening story — genres, eras, vibes, streaks, and top repeats.</p>
</div>

<div class="statsfilters">
	<div class="chips" role="tablist" aria-label="Stats timeframe">
		{#each ranges as option (option.value)}
			<button
				class="chip"
				class:active={!year && !customActive && range === option.value}
				type="button"
				role="tab"
				aria-selected={!year && !customActive && range === option.value}
				onclick={() => selectRange(option.value)}
			>
				{option.label}
			</button>
		{/each}
	</div>

	<label class="statsyear">
		<span class="muted">Year</span>
		<select
			value={year ?? ''}
			onchange={(event) =>
				selectYear(event.currentTarget.value ? Number(event.currentTarget.value) : null)}
			aria-label="Filter stats by year"
		>
			<option value="">All years</option>
			{#if year && !availableYears.includes(year)}
				<option value={year}>{year}</option>
			{/if}
			{#each availableYears as option (option)}
				<option value={option}>{option}</option>
			{/each}
		</select>
	</label>

	<div class="daterange" role="group" aria-label="Custom date range">
		<label>
			<span class="muted">From</span>
			<input type="date" bind:value={from} aria-label="Stats from date" />
		</label>
		<label>
			<span class="muted">To</span>
			<input type="date" bind:value={to} aria-label="Stats to date" />
		</label>
		<button
			class="tonal"
			type="button"
			onclick={applyCustomRange}
			disabled={!from || !to || from > to}
		>
			Apply
		</button>
		<button
			class="textbtn"
			type="button"
			onclick={clearTimeframe}
			disabled={!year && !from && !to}
		>
			Clear
		</button>
	</div>
</div>

<div style="height:16px"></div>

{#if loading}
	<div class="loadingline">Loading statistics…</div>
{:else if error}
	<div class="notice" role="alert">{error}</div>
{:else if stats}
	{#if stats.totals.plays > 0 && stats.wrapped}
		<section class="wrapped-banner" aria-label="Wrapped summary">
			<div class="wrapped-banner-main">
				<div class="wrapped-eyebrow">
					<Sparkles size={13} />
					<span>{wrappedTitle.toUpperCase()}</span>
					<span class="dot">·</span>
					<span>{stats.wrapped.personality.badge}</span>
				</div>
				<h2>{stats.wrapped.personality.title}</h2>
				<p>{stats.wrapped.personality.description}</p>
				<div class="wrapped-chips">
					<span class="wrapped-chip">
						<Clock size={12} /> {formatCount(stats.wrapped.minutesListened)} min listened
					</span>
					{#if stats.wrapped.topGenre}
						<span class="wrapped-chip">
							<Tag size={12} /> #{1} Genre: {stats.wrapped.topGenre.genre} ({pct(stats.wrapped.topGenre.share)})
						</span>
					{/if}
					{#if stats.wrapped.longestStreakDays > 1}
						<span class="wrapped-chip">
							<Flame size={12} /> {stats.wrapped.longestStreakDays}-day streak
						</span>
					{/if}
					{#if stats.wrapped.topDecade}
						<span class="wrapped-chip">
							<Disc3 size={12} /> Top Era: {stats.wrapped.topDecade.label}
						</span>
					{/if}
				</div>
			</div>
			<div class="wrapped-banner-cta">
				<button
					class="filled wrapped-btn"
					type="button"
					onclick={() => {
						wrappedSlide = 0;
						wrappedOpen = true;
					}}
				>
					<Sparkles size={15} /> View Wrapped Story
				</button>
				<small class="muted">{stats.wrapped.funFact}</small>
			</div>
		</section>
	{/if}

	<div class="statgrid">
		<div class="statcard">
			<span class="statlabel"><Play size={12} /> Total plays</span>
			<strong>{formatCount(stats.totals.plays)}</strong>
			{#if stats.totals.activeDays}
				<small>{formatCount(stats.totals.activeDays)} active days</small>
			{/if}
		</div>
		<div class="statcard">
			<span class="statlabel"><Clock size={12} /> Listening time</span>
			<strong>{formatDurationLong(stats.totals.listenedSecs)}</strong>
			<small>{formatCount(stats.totals.completedPlays)} completed</small>
		</div>
		<div class="statcard">
			<span class="statlabel"><Music2 size={12} /> Unique tracks</span>
			<strong>{formatCount(stats.totals.uniqueTracks)}</strong>
			<small>{formatCount(stats.totals.uniqueArtists)} artists</small>
		</div>
		<div class="statcard">
			<span class="statlabel"><Tag size={12} /> Genres explored</span>
			<strong>{formatCount(stats.totals.uniqueGenres ?? stats.topGenres?.length ?? 0)}</strong>
			{#if stats.wrapped && stats.wrapped.longestStreakDays > 0}
				<small>Best streak: {stats.wrapped.longestStreakDays}d</small>
			{/if}
		</div>
	</div>

	{#if (stats.topGenres && stats.topGenres.length > 0) || (stats.topDecades && stats.topDecades.length > 0) || (stats.topMoods && stats.topMoods.length > 0)}
		<div class="wrapped-panels">
			<section class="panel">
				<div class="panel-title">
					<h2>Top genres</h2>
					{#if stats.topGenres?.length}
						<span class="pill">{stats.topGenres.length} genres</span>
					{/if}
				</div>
				{#if stats.topGenres?.length}
					<div class="genre-stacked" aria-hidden="true">
						{#each stats.topGenres.slice(0, 6) as row, i (row.genre)}
							<span
								style="width:{Math.max(4, row.share * 100)}%;background:{genrePalette[i % genrePalette.length]}"
								title={`${row.genre} (${pct(row.share)})`}
							></span>
						{/each}
					</div>
					<div class="leaderboard">
						{#each stats.topGenres as row, index (row.genre)}
							<div class="leaderrow">
								<span class="rank" class:top={index < 3}>#{index + 1}</span>
								<span
									class="genre-dot"
									style="background:{genrePalette[index % genrePalette.length]}"
								></span>
								<span class="leadertext">
									<strong>{row.genre}</strong>
									<small>
										{pct(row.share)} · {row.uniqueTracks} {row.uniqueTracks === 1 ? 'track' : 'tracks'} · {formatDurationLong(row.listenedSecs)}
									</small>
								</span>
								<span class="leaderplays">
									{playCountLabel(row.plays)}
									<button
										class="iconbtn"
										type="button"
										onclick={() => playGenre(row)}
										aria-label={`Play ${row.genre}`}
										title={`Play ${row.genre}`}
									>
										<Play size={13} />
									</button>
								</span>
								<div class="leaderbar" aria-hidden="true">
									<span
										style="width:{(row.plays / maxGenrePlays) * 100}%;background:{genrePalette[index % genrePalette.length]}"
									></span>
								</div>
							</div>
						{/each}
					</div>
				{:else}
					<p class="muted" style="font-size:11px">No genre tags recorded in this timeframe yet.</p>
				{/if}
			</section>

			<section class="panel">
				<div class="panel-title">
					<h2>Eras, vibes & habits</h2>
				</div>
				<div class="habits-stack">
					{#if stats.topDecades?.length}
						<div class="habit-block">
							<span class="habit-label">Top eras</span>
							<div class="era-bars">
								{#each stats.topDecades.slice(0, 5) as dec (dec.decade)}
									<div class="era-row">
										<span class="era-name">{dec.label}</span>
										<div class="era-track">
											<span style="width:{Math.max(6, dec.share * 100)}%"></span>
										</div>
										<span class="era-pct muted tabular">{pct(dec.share)}</span>
									</div>
								{/each}
							</div>
						</div>
					{/if}

					{#if stats.topMoods?.length}
						<div class="habit-block">
							<span class="habit-label">AudioMuse sound vibes</span>
							<div class="mood-pills">
								{#each stats.topMoods as mood, i (mood.mood)}
									<span
										class="mood-pill"
										style="border-color:{genrePalette[i % genrePalette.length]}"
									>
										<strong>{mood.mood}</strong>
										<small class="muted">{pct(mood.share)}</small>
									</span>
								{/each}
							</div>
						</div>
					{/if}

					{#if stats.wrapped && stats.totals.plays > 0}
						<div class="habit-block">
							<span class="habit-label">Listening profile</span>
							<div class="habit-metrics">
								<div class="habit-metric">
									<span class="muted"><Compass size={12} /> Discovery rate</span>
									<strong>{pct(stats.wrapped.discoveryScore)}</strong>
									<small class="muted">
										{stats.wrapped.discoveryScore >= 0.6 ? 'Explorer' : stats.wrapped.discoveryScore <= 0.35 ? 'Comfort repeater' : 'Balanced'}
									</small>
								</div>
								<div class="habit-metric">
									<span class="muted"><Flame size={12} /> Longest streak</span>
									<strong>{stats.wrapped.longestStreakDays}d</strong>
									<small class="muted">Current: {stats.wrapped.currentStreakDays}d</small>
								</div>
								<div class="habit-metric">
									<span class="muted"><Clock size={12} /> Peak hour</span>
									<strong>{stats.wrapped.peakHour ? formatHour(stats.wrapped.peakHour.hour) : '—'}</strong>
									<small class="muted">
										{stats.wrapped.peakWeekday ? weekdays[stats.wrapped.peakWeekday.weekday] : '—'}
									</small>
								</div>
								<div class="habit-metric">
									<span class="muted"><Music2 size={12} /> Completion</span>
									<strong>{pct(stats.wrapped.completionRate)}</strong>
									<small class="muted">Avg {formatDurationLong(stats.wrapped.avgDailySecs)}/day</small>
								</div>
							</div>
						</div>
					{/if}
				</div>
			</section>
		</div>
	{/if}

	{#if stats.byMonth && stats.byMonth.length > 1}
		<section class="panel monthlypanel">
			<div class="panel-title">
				<h2>Monthly activity</h2>
				<span class="pill">{stats.byMonth.length} months</span>
			</div>
			<div class="barchart monthchart" role="group" aria-label="Plays by month">
				{#each stats.byMonth as bucket, index (bucket.month ?? bucket.date ?? index)}
					<button
						class="barcol"
						class:peak={bucket.plays === maxMonthPlays && bucket.plays > 0}
						type="button"
						aria-label={`${bucket.month ?? bucket.date ?? 'Month'} — ${bucket.plays} ${playWord(bucket.plays)}, ${Math.round(bucket.listenedSecs / 60)} minutes`}
					>
						<span class="bartip">
							{bucket.month ?? bucket.date} · {bucket.plays} {playWord(bucket.plays)} ·
							{Math.round(bucket.listenedSecs / 60)} min
						</span>
						<div class="bar" style="height:{barPercent(bucket, maxMonthPlays)}"></div>
						<span class="barlabel">{monthLabel(bucket.month ?? bucket.date)}</span>
					</button>
				{/each}
			</div>
		</section>
	{/if}

	{#if stats.totals.plays === 0}
		<div class="notice info" style="margin-bottom:14px">
			No plays recorded in this timeframe yet — start listening and your stats will fill in automatically.
		</div>
	{/if}

	<div class="statsgrid">
		<section class="panel">
			<div class="panel-title"><h2>Top tracks</h2></div>
			{#if stats.topTracks.length}
				<div class="leaderboard">
					{#each stats.topTracks as row, index (row.trackId)}
						<div class="leaderrow" role="listitem" oncontextmenu={(event) => void openMenuById(row.trackId, event)}>
							<span class="rank" class:top={index < 3}>#{index + 1}</span>
							<Cover src={row.artworkUrl} alt="" />
							<span class="leadertext">
								<strong>{row.title}</strong>
								<small>{row.artist} · {row.album}</small>
							</span>
							<span class="leaderplays">
								{playCountLabel(row.plays)}
								<button
									class="iconbtn"
									type="button"
									onclick={() => void openEditById(row.trackId)}
									aria-label={`Edit metadata for ${row.title}`}
									title="Edit metadata"
								>
									<Pencil size={12} />
								</button>
								<button
									class="iconbtn"
									type="button"
									onclick={(event) => void openMenuById(row.trackId, event)}
									aria-label={`More actions for ${row.title}`}
									title="Track actions (lyrics, playlists, match…)"
								>
									<MoreHorizontal size={13} />
								</button>
								<button
									class="iconbtn"
									type="button"
									onclick={() => playTrack(row)}
									aria-label={`Play ${row.title}`}
									title="Play"
								>
									<Play size={13} />
								</button>
							</span>
							<div class="leaderbar" aria-hidden="true">
								<span style="width:{(row.plays / maxTrackPlays) * 100}%"></span>
							</div>
						</div>
					{/each}
				</div>
			{:else}
				<p class="muted" style="font-size:11px">No tracks in this timeframe.</p>
			{/if}
		</section>

		<section class="panel">
			<div class="panel-title"><h2>Top artists</h2></div>
			{#if stats.topArtists.length}
				<div class="leaderboard">
					{#each stats.topArtists as row, index (row.artist)}
						<div class="leaderrow">
							<span class="rank" class:top={index < 3}>#{index + 1}</span>
							{#if row.artworkUrl}
								<Cover src={row.artworkUrl} alt="" />
							{:else}
								<span class="leadermonogram">{row.artist.slice(0, 1).toUpperCase()}</span>
							{/if}
							<span class="leadertext">
								<strong>{row.artist}</strong>
								<small>{formatDurationLong(row.listenedSecs)} listened</small>
							</span>
							<span class="leaderplays">
								{playCountLabel(row.plays)}
								<button
									class="iconbtn"
									type="button"
									onclick={() => playArtist(row)}
									aria-label={`Play ${row.artist}`}
									title="Play"
								>
									<Play size={13} />
								</button>
							</span>
							<div class="leaderbar" aria-hidden="true">
								<span style="width:{(row.plays / maxArtistPlays) * 100}%"></span>
							</div>
						</div>
					{/each}
				</div>
			{:else}
				<p class="muted" style="font-size:11px">No artists in this timeframe.</p>
			{/if}
		</section>

		<section class="panel">
			<div class="panel-title"><h2>Top albums</h2></div>
			{#if stats.topAlbums.length}
				<div class="leaderboard">
					{#each stats.topAlbums as row, index (row.album + '-' + row.albumArtist)}
						<div class="leaderrow">
							<span class="rank" class:top={index < 3}>#{index + 1}</span>
							<Cover src={row.artworkUrl} alt="" />
							<span class="leadertext">
								<strong>{row.album}</strong>
								<small>{row.albumArtist}</small>
							</span>
							<span class="leaderplays">
								{playCountLabel(row.plays)}
								<button
									class="iconbtn"
									type="button"
									onclick={() => playAlbum(row)}
									aria-label={`Play ${row.album}`}
									title="Play"
								>
									<Play size={13} />
								</button>
							</span>
							<div class="leaderbar" aria-hidden="true">
								<span style="width:{(row.plays / maxAlbumPlays) * 100}%"></span>
							</div>
						</div>
					{/each}
				</div>
			{:else}
				<p class="muted" style="font-size:11px">No albums in this timeframe.</p>
			{/if}
		</section>
	</div>

	<div class="bottomgrid">
		<section class="panel">
			<div class="panel-title"><h2>24-hour activity</h2></div>
			<div class="barchart" role="group" aria-label="Plays by hour">
				{#each stats.byHour as bucket (bucket.hour)}
					<button
						class="barcol"
						class:peak={bucket.plays === maxHourPlays && bucket.plays > 0}
						type="button"
						aria-label={`${bucket.hour}:00 — ${bucket.plays} ${playWord(bucket.plays)}, ${Math.round(bucket.listenedSecs / 60)} minutes`}
					>
						<span class="bartip">
							{bucket.hour}:00 · {bucket.plays} {playWord(bucket.plays)} · {Math.round(bucket.listenedSecs / 60)} min
						</span>
						<div class="bar" style="height:{barPercent(bucket, maxHourPlays)}"></div>
						<span class="barlabel">{hourLabel(bucket.hour ?? 0)}</span>
					</button>
				{/each}
			</div>
		</section>

		<section class="panel">
			<div class="panel-title"><h2>Day of week</h2></div>
			<div class="barchart weekchart" role="group" aria-label="Plays by weekday">
				{#each stats.byWeekday as bucket, index (bucket.weekday)}
					<button
						class="barcol"
						class:peak={bucket.plays === maxWeekdayPlays && bucket.plays > 0}
						type="button"
						aria-label={`${weekdays[index]} — ${bucket.plays} ${playWord(bucket.plays)}, ${Math.round(bucket.listenedSecs / 60)} minutes`}
					>
						<span class="bartip">
							{weekdays[index]} · {bucket.plays} {playWord(bucket.plays)} · {Math.round(bucket.listenedSecs / 60)} min
						</span>
						<div class="bar" style="height:{barPercent(bucket, maxWeekdayPlays)}"></div>
						<span class="barlabel">{weekdays[index]}</span>
					</button>
				{/each}
			</div>
		</section>
	</div>

	<section class="panel">
		<div class="panel-title">
			<h2>Recent plays</h2>
			<span class="pill">{stats.recentPlays.length} event{stats.recentPlays.length === 1 ? '' : 's'}</span>
		</div>
		{#if stats.recentPlays.length}
			<div class="tablewrap" style="border:0">
				<table class="queuetable recenttable">
					<thead>
						<tr>
							<th><span>Track</span></th>
							<th class="albumcell"><span>Album</span></th>
							<th style="width:92px"><span>Source</span></th>
							<th style="width:150px"><span>Played</span></th>
							<th style="width:124px" aria-label="Actions"></th>
						</tr>
					</thead>
					<tbody>
						{#each stats.recentPlays as event (event.eventId)}
							<tr oncontextmenu={(e) => void openMenuById(event.trackId, e)}>
								<td>
									<div class="trackcell">
										<Cover src={event.artworkUrl} alt="" />
										<span class="trackcelltext">
											<span class="tracktitle">{event.title}</span>
											<small>{event.artist}</small>
										</span>
									</div>
								</td>
								<td class="albumcell muted" style="font-size:10.5px">{event.album}</td>
								<td><span class="badge">{event.source}</span></td>
								<td class="recentwhen">
									<strong>{timeAgo(event.playedAt)}</strong>
									{playAtLabel(event.playedAt)}
								</td>
								<td>
									<div class="rowactions">
										<button
											class="iconbtn"
											type="button"
											onclick={() => void saveForLaterById(event.trackId)}
											aria-label={`Save ${event.title} for later`}
											title="Save for later"
										>
											<Bookmark size={13} />
										</button>
										<button
											class="iconbtn"
											type="button"
											onclick={() => void openEditById(event.trackId)}
											aria-label={`Edit metadata for ${event.title}`}
											title="Edit metadata"
										>
											<Pencil size={13} />
										</button>
										<button
											class="iconbtn"
											type="button"
											onclick={(e) => void openMenuById(event.trackId, e)}
											aria-label={`Actions for ${event.title}`}
											title="Track actions (lyrics, playlists, match…)"
										>
											<MoreHorizontal size={13} />
										</button>
										<button
											class="iconbtn"
											type="button"
											onclick={() =>
												playTrack({
													trackId: event.trackId,
													title: event.title,
													artist: event.artist,
													album: event.album,
													artworkUrl: event.artworkUrl,
													plays: 1,
													listenedSecs: event.listenedSecs
												})}
											aria-label={`Play ${event.title}`}
											title="Play"
										>
											<Play size={13} />
										</button>
									</div>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{:else}
			<div class="emptystate" style="border:0;padding:24px">
				<BarChart3 size={20} />
				<span>No plays recorded yet.</span>
			</div>
		{/if}
	</section>

	<div class="muted" style="font-size:10px;margin-top:12px;display:flex;align-items:center;gap:5px">
		<Disc3 size={12} /> Listening time is based on actual seconds played, paused time excluded.
	</div>

	{#if wrappedOpen && stats.wrapped}
		<div
			class="story-backdrop"
			role="dialog"
			aria-modal="true"
			aria-label={wrappedTitle}
			onclick={(e) => { if (e.target === e.currentTarget) wrappedOpen = false; }}
		>
			<div class="story-card" data-slide={wrappedSlide}>
				<div class="story-progress">
					{#each Array.from({ length: WRAPPED_SLIDES }, (_, idx) => idx) as idx (idx)}
						<button
							type="button"
							class="story-bar"
							class:active={idx === wrappedSlide}
							class:done={idx < wrappedSlide}
							aria-label={`Go to slide ${idx + 1}`}
							onclick={() => (wrappedSlide = idx)}
						></button>
					{/each}
				</div>

				<div class="story-top">
					<span class="story-tag"><Sparkles size={12} /> {wrappedTitle}</span>
					<button
						class="iconbtn"
						type="button"
						aria-label="Close Wrapped story"
						onclick={() => (wrappedOpen = false)}
					>
						<X size={18} />
					</button>
				</div>

				<div class="story-body">
					{#if wrappedSlide === 0}
						<span class="story-kicker">YOUR LISTENING TIME</span>
						<div class="story-hero-num">{formatCount(stats.wrapped.minutesListened)}</div>
						<h3>minutes of music</h3>
						<p>
							That’s <strong>{stats.wrapped.totalHours} hours</strong> across
							<strong>{formatCount(stats.totals.plays)} plays</strong> and
							<strong>{formatCount(stats.totals.uniqueTracks)} unique tracks</strong>.
						</p>
						<div class="story-pill-row">
							<span>{stats.wrapped.activeDays} active days</span>
							{#if stats.wrapped.longestStreakDays > 0}
								<span>{stats.wrapped.longestStreakDays}-day best streak</span>
							{/if}
						</div>
						<small class="story-foot">{stats.wrapped.funFact}</small>
					{:else if wrappedSlide === 1}
						<span class="story-kicker">YOUR SOUND PERSONA</span>
						<div class="story-badge">{stats.wrapped.personality.badge}</div>
						<h3>{stats.wrapped.personality.title}</h3>
						<p>{stats.wrapped.personality.description}</p>
						<div class="story-stat-pair">
							<div>
								<small>Peak listening hour</small>
								<strong>{stats.wrapped.peakHour ? formatHour(stats.wrapped.peakHour.hour) : '—'}</strong>
							</div>
							<div>
								<small>Favorite day</small>
								<strong>{stats.wrapped.peakWeekday ? weekdays[stats.wrapped.peakWeekday.weekday] : '—'}</strong>
							</div>
							<div>
								<small>Discovery score</small>
								<strong>{pct(stats.wrapped.discoveryScore)}</strong>
							</div>
						</div>
					{:else if wrappedSlide === 2}
						<span class="story-kicker">YOUR GENRES & VIBES</span>
						{#if stats.wrapped.topGenre}
							<h3>{stats.wrapped.topGenre.genre}</h3>
							<p>
								Your #1 genre made up <strong>{pct(stats.wrapped.topGenre.share)}</strong> of your tagged plays.
							</p>
						{:else}
							<h3>Your Sonic Palette</h3>
							<p>Tag your tracks with genres or let AudioMuse analyze moods to deepen this view.</p>
						{/if}
						{#if stats.topGenres?.length}
							<div class="story-genres">
								{#each stats.topGenres.slice(0, 5) as g, i (g.genre)}
									<div class="story-genre-row">
										<span>#{i + 1} {g.genre}</span>
										<div class="story-genre-bar">
											<span style="width:{Math.max(8, g.share * 100)}%;background:{genrePalette[i % genrePalette.length]}"></span>
										</div>
										<span class="tabular">{pct(g.share)}</span>
									</div>
								{/each}
							</div>
						{/if}
						{#if stats.topMoods?.length}
							<div class="story-pill-row">
								{#each stats.topMoods.slice(0, 4) as m (m.mood)}
									<span>{m.mood} · {pct(m.share)}</span>
								{/each}
							</div>
						{/if}
					{:else if wrappedSlide === 3}
						<span class="story-kicker">YOUR #1 OBSESSIONS</span>
						{#if stats.wrapped.topArtist}
							<div class="story-spotlight">
								{#if stats.wrapped.topArtist.artworkUrl}
									<div class="story-art">
										<Cover src={stats.wrapped.topArtist.artworkUrl} alt="" />
									</div>
								{/if}
								<div>
									<small>TOP ARTIST</small>
									<strong>{stats.wrapped.topArtist.artist}</strong>
									<span>{playCountLabel(stats.wrapped.topArtist.plays)} · {pct(stats.wrapped.topArtist.share)} of plays</span>
								</div>
							</div>
						{/if}
						{#if stats.wrapped.topTrack}
							<div class="story-spotlight">
								<div class="story-art">
									<Cover src={stats.wrapped.topTrack.artworkUrl} alt="" />
								</div>
								<div style="flex:1;min-width:0">
									<small>TOP TRACK</small>
									<strong>{stats.wrapped.topTrack.title}</strong>
									<span>{stats.wrapped.topTrack.artist} · {playCountLabel(stats.wrapped.topTrack.plays)}</span>
								</div>
								<button
									class="filled"
									type="button"
									onclick={() => stats?.wrapped?.topTrack && playTrack(stats.wrapped.topTrack)}
								>
									<Play size={14} /> Play
								</button>
							</div>
						{/if}
					{:else}
						<span class="story-kicker">{wrappedTitle.toUpperCase()}</span>
						<div class="poster-grid">
							<div>
								<small class="poster-head">TOP ARTISTS</small>
								<ol class="poster-list">
									{#each stats.topArtists.slice(0, 5) as a (a.artist)}
										<li>{a.artist}</li>
									{/each}
								</ol>
							</div>
							<div>
								<small class="poster-head">TOP SONGS</small>
								<ol class="poster-list">
									{#each stats.topTracks.slice(0, 5) as t (t.trackId)}
										<li>{t.title}</li>
									{/each}
								</ol>
							</div>
						</div>
						<div class="poster-footer">
							<div>
								<small>MINUTES</small>
								<strong>{formatCount(stats.wrapped.minutesListened)}</strong>
							</div>
							<div>
								<small>TOP GENRE</small>
								<strong>{stats.wrapped.topGenre?.genre ?? '—'}</strong>
							</div>
							<div>
								<small>PERSONA</small>
								<strong>{stats.wrapped.personality.badge}</strong>
							</div>
						</div>
					{/if}
				</div>

				<div class="story-nav">
					<button
						class="outlined"
						type="button"
						disabled={wrappedSlide === 0}
						onclick={() => (wrappedSlide = Math.max(0, wrappedSlide - 1))}
					>
						<ChevronLeft size={15} /> Previous
					</button>
					<span class="muted tabular">{wrappedSlide + 1} / {WRAPPED_SLIDES}</span>
					{#if wrappedSlide < WRAPPED_SLIDES - 1}
						<button
							class="filled"
							type="button"
							onclick={() => (wrappedSlide = Math.min(WRAPPED_SLIDES - 1, wrappedSlide + 1))}
						>
							Next <ChevronRight size={15} />
						</button>
					{:else}
						<button class="filled" type="button" onclick={() => (wrappedOpen = false)}>
							Done
						</button>
					{/if}
				</div>
			</div>
		</div>
	{/if}
{/if}

<style>
	.wrapped-banner {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 18px;
		flex-wrap: wrap;
		padding: 20px 22px;
		margin-bottom: 16px;
		border-radius: 16px;
		border: 1px solid color-mix(in srgb, var(--accent) 42%, var(--line));
		background: linear-gradient(
			135deg,
			color-mix(in srgb, var(--accent) 22%, var(--surface)) 0%,
			color-mix(in srgb, #f472b6 14%, var(--surface)) 55%,
			var(--surface) 100%
		);
	}
	.wrapped-banner-main {
		flex: 1;
		min-width: 240px;
	}
	.wrapped-eyebrow {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-size: 11px;
		font-weight: 700;
		letter-spacing: 0.08em;
		color: var(--accent);
		margin-bottom: 6px;
	}
	.wrapped-banner h2 {
		margin: 0 0 4px;
		font-size: 1.55rem;
	}
	.wrapped-banner p {
		margin: 0 0 12px;
		color: var(--muted);
		font-size: 13px;
		max-width: 56ch;
	}
	.wrapped-chips {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.wrapped-chip {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 4px 10px;
		border-radius: 999px;
		font-size: 11.5px;
		font-weight: 600;
		background: color-mix(in srgb, var(--surface-highest) 80%, transparent);
		border: 1px solid var(--line);
	}
	.wrapped-banner-cta {
		display: flex;
		flex-direction: column;
		align-items: flex-end;
		gap: 8px;
		max-width: 260px;
		text-align: right;
	}
	.wrapped-btn {
		padding: 10px 16px;
		font-weight: 600;
	}

	.wrapped-panels {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 320px), 1fr));
		gap: 14px;
		margin-bottom: 14px;
	}
	.genre-stacked {
		display: flex;
		height: 10px;
		border-radius: 999px;
		overflow: hidden;
		gap: 2px;
		margin-bottom: 14px;
		background: var(--surface-high);
	}
	.genre-stacked span {
		display: block;
		height: 100%;
		border-radius: 999px;
	}
	.genre-dot {
		width: 10px;
		height: 10px;
		border-radius: 999px;
		flex-shrink: 0;
	}
	.habits-stack {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}
	.habit-label {
		display: block;
		font-size: 11px;
		font-weight: 700;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--muted);
		margin-bottom: 8px;
	}
	.era-bars {
		display: flex;
		flex-direction: column;
		gap: 7px;
	}
	.era-row {
		display: grid;
		grid-template-columns: 48px 1fr 40px;
		align-items: center;
		gap: 10px;
		font-size: 12px;
	}
	.era-name {
		font-weight: 600;
	}
	.era-track {
		height: 8px;
		border-radius: 999px;
		background: var(--surface-high);
		overflow: hidden;
	}
	.era-track span {
		display: block;
		height: 100%;
		border-radius: 999px;
		background: var(--accent);
	}
	.era-pct {
		text-align: right;
		font-size: 11px;
	}
	.mood-pills {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.mood-pill {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		padding: 5px 11px;
		border-radius: 999px;
		border: 1px solid var(--accent);
		background: var(--surface-high);
		font-size: 12px;
	}
	.habit-metrics {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 10px;
	}
	.habit-metric {
		padding: 10px 12px;
		border-radius: 10px;
		background: var(--surface-high);
		border: 1px solid var(--line);
		display: flex;
		flex-direction: column;
		gap: 2px;
	}
	.habit-metric span {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		font-size: 11px;
	}
	.habit-metric strong {
		font-size: 1.15rem;
	}
	.habit-metric small {
		font-size: 11px;
	}

	/* Interactive Wrapped Story Modal */
	.story-backdrop {
		position: fixed;
		inset: 0;
		z-index: 90;
		background: rgb(8 6 14 / 0.8);
		backdrop-filter: blur(12px);
		display: grid;
		place-items: center;
		padding: 18px;
	}
	.story-card {
		width: min(500px, 100%);
		min-height: 490px;
		border-radius: 22px;
		padding: 18px 22px 20px;
		display: flex;
		flex-direction: column;
		gap: 14px;
		border: 1px solid color-mix(in srgb, var(--accent) 40%, var(--line));
		background: linear-gradient(
			160deg,
			color-mix(in srgb, var(--accent) 28%, var(--surface)) 0%,
			var(--surface-low) 58%,
			color-mix(in srgb, #f472b6 18%, var(--surface-low)) 100%
		);
		box-shadow: 0 24px 60px rgb(0 0 0 / 0.55);
	}
	.story-card[data-slide='1'] {
		background: linear-gradient(160deg, color-mix(in srgb, #38bdf8 26%, var(--surface)) 0%, var(--surface-low) 100%);
	}
	.story-card[data-slide='2'] {
		background: linear-gradient(160deg, color-mix(in srgb, #f472b6 26%, var(--surface)) 0%, var(--surface-low) 100%);
	}
	.story-card[data-slide='3'] {
		background: linear-gradient(160deg, color-mix(in srgb, #34d399 24%, var(--surface)) 0%, var(--surface-low) 100%);
	}
	.story-progress {
		display: grid;
		grid-template-columns: repeat(5, 1fr);
		gap: 6px;
	}
	.story-bar {
		height: 4px;
		border-radius: 999px;
		background: rgb(255 255 255 / 0.22);
	}
	.story-bar.done,
	.story-bar.active {
		background: var(--accent);
	}
	.story-top {
		display: flex;
		justify-content: space-between;
		align-items: center;
	}
	.story-tag {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font-size: 12px;
		font-weight: 700;
		color: var(--accent);
	}
	.story-body {
		flex: 1;
		display: flex;
		flex-direction: column;
		justify-content: center;
		gap: 12px;
	}
	.story-kicker {
		font-size: 11px;
		font-weight: 700;
		letter-spacing: 0.1em;
		color: var(--accent);
	}
	.story-hero-num {
		font-size: clamp(2.8rem, 8vw, 4.2rem);
		font-weight: 800;
		line-height: 1;
		letter-spacing: -0.03em;
	}
	.story-body h3 {
		margin: 0;
		font-size: 1.6rem;
	}
	.story-body p {
		margin: 0;
		color: var(--muted);
		font-size: 14px;
	}
	.story-badge {
		align-self: flex-start;
		padding: 4px 12px;
		border-radius: 999px;
		font-size: 11px;
		font-weight: 800;
		letter-spacing: 0.08em;
		background: var(--accent);
		color: var(--on-accent);
	}
	.story-pill-row {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.story-pill-row span {
		padding: 5px 11px;
		border-radius: 999px;
		font-size: 12px;
		background: rgb(255 255 255 / 0.08);
		border: 1px solid var(--line);
	}
	.story-foot {
		color: var(--muted);
		font-size: 12px;
	}
	.story-stat-pair {
		display: grid;
		grid-template-columns: repeat(3, 1fr);
		gap: 10px;
		margin-top: 6px;
	}
	.story-stat-pair > div {
		padding: 10px;
		border-radius: 12px;
		background: rgb(255 255 255 / 0.06);
		border: 1px solid var(--line);
		display: flex;
		flex-direction: column;
		gap: 4px;
	}
	.story-stat-pair small {
		font-size: 10.5px;
		color: var(--muted);
	}
	.story-genres {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
	.story-genre-row {
		display: grid;
		grid-template-columns: 115px 1fr 40px;
		align-items: center;
		gap: 10px;
		font-size: 12.5px;
	}
	.story-genre-row > span:first-child {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-weight: 600;
	}
	.story-genre-bar {
		height: 8px;
		border-radius: 999px;
		background: rgb(255 255 255 / 0.12);
		overflow: hidden;
	}
	.story-genre-bar span {
		display: block;
		height: 100%;
		border-radius: 999px;
	}
	.story-spotlight {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 12px;
		border-radius: 14px;
		background: rgb(255 255 255 / 0.06);
		border: 1px solid var(--line);
	}
	.story-spotlight small {
		display: block;
		font-size: 10px;
		font-weight: 700;
		letter-spacing: 0.08em;
		color: var(--accent);
	}
	.story-spotlight strong {
		display: block;
		font-size: 1.05rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.story-spotlight span {
		font-size: 12px;
		color: var(--muted);
	}
	.story-art {
		width: 58px;
		height: 58px;
		border-radius: 10px;
		overflow: hidden;
		flex-shrink: 0;
	}
	.poster-grid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 16px;
		padding: 14px;
		border-radius: 14px;
		background: rgb(255 255 255 / 0.06);
		border: 1px solid var(--line);
	}
	.poster-head {
		display: block;
		font-size: 10px;
		font-weight: 700;
		letter-spacing: 0.08em;
		color: var(--accent);
		margin-bottom: 8px;
	}
	.poster-list {
		margin: 0;
		padding-left: 18px;
		display: flex;
		flex-direction: column;
		gap: 6px;
		font-size: 12.5px;
		font-weight: 600;
	}
	.poster-footer {
		display: grid;
		grid-template-columns: repeat(3, 1fr);
		gap: 10px;
		padding-top: 8px;
		border-top: 1px solid var(--line);
	}
	.poster-footer small {
		display: block;
		font-size: 10px;
		color: var(--muted);
		letter-spacing: 0.06em;
	}
	.poster-footer strong {
		font-size: 0.95rem;
	}
	.story-nav {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		padding-top: 8px;
		border-top: 1px solid var(--line);
	}
	@media (max-width: 640px) {
		.wrapped-banner-cta {
			align-items: flex-start;
			text-align: left;
		}
		.story-stat-pair,
		.poster-grid {
			grid-template-columns: 1fr;
		}
	}
</style>
