<script lang="ts">
	import { onMount } from 'svelte';
	import { BarChart3, Clock, Disc3, Music2, Play, Users } from 'lucide-svelte';
	import {
		api,
		type Stats,
		type StatsBucket,
		type StatsRange,
		type StatsTopAlbum,
		type StatsTopArtist,
		type StatsTopTrack
	} from '$lib/stores/api';
	import { player } from '$lib/stores/player.svelte';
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

	let range = $state<StatsRange>('30d');
	let year = $state<number | null>(null);
	let from = $state('');
	let to = $state('');
	let availableYears = $state<number[]>([]);
	let stats = $state<Stats | null>(null);
	let loading = $state(true);
	let error = $state('');

	const maxTrackPlays = $derived(Math.max(1, ...(stats?.topTracks.map((row) => row.plays) ?? [0])));
	const maxArtistPlays = $derived(Math.max(1, ...(stats?.topArtists.map((row) => row.plays) ?? [0])));
	const maxAlbumPlays = $derived(Math.max(1, ...(stats?.topAlbums.map((row) => row.plays) ?? [0])));
	const maxHourPlays = $derived(Math.max(1, ...(stats?.byHour.map((bucket) => bucket.plays) ?? [0])));
	const maxWeekdayPlays = $derived(
		Math.max(1, ...(stats?.byWeekday.map((bucket) => bucket.plays) ?? [0]))
	);
	const maxMonthPlays = $derived(Math.max(1, ...(stats?.byMonth?.map((bucket) => bucket.plays) ?? [0])));
	const customActive = $derived(Boolean(from && to));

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

<div class="pagetitle">
	<h1>Stats</h1>
	<p>Your listening habits, from late-night marathons to quiet morning repeats.</p>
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
	<div class="statgrid">
		<div class="statcard">
			<span class="statlabel"><Play size={12} /> Total plays</span>
			<strong>{formatCount(stats.totals.plays)}</strong>
		</div>
		<div class="statcard">
			<span class="statlabel"><Clock size={12} /> Listening time</span>
			<strong>{formatDurationLong(stats.totals.listenedSecs)}</strong>
			<small>{formatCount(stats.totals.completedPlays)} completed</small>
		</div>
		<div class="statcard">
			<span class="statlabel"><Music2 size={12} /> Unique tracks</span>
			<strong>{formatCount(stats.totals.uniqueTracks)}</strong>
		</div>
		<div class="statcard">
			<span class="statlabel"><Users size={12} /> Unique artists</span>
			<strong>{formatCount(stats.totals.uniqueArtists)}</strong>
		</div>
	</div>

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
						<div class="leaderrow">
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
							<span class="leadermonogram">{row.artist.slice(0, 1).toUpperCase()}</span>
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
							<th style="width:36px" aria-label="Play"></th>
						</tr>
					</thead>
					<tbody>
						{#each stats.recentPlays as event (event.eventId)}
							<tr>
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
{/if}
