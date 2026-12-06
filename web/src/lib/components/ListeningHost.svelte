<script lang="ts">
	import { onMount, tick, type Snippet } from 'svelte';
	import { player } from '$lib/stores/player.svelte';
	import { api, type SavedRoom } from '$lib/stores/api';

	let { radioActive, visible, children }: { radioActive: boolean; visible: boolean; children: Snippet<[Snippet]> } = $props();

	type PlaybackUpdate = {
		queue: number[];
		trackId: number | null;
		queueIndex: number | null;
		positionSecs: number;
		playing: boolean;
		approvedRequestId?: string;
	};
	type Invite = { inviteCode: string; inviteExpiresAt: number };
	type Room = Invite & {
		roomId: string;
		expiresAt: number;
		state: { serverTime: number };
		savedRoomId?: string | null;
	};
	type Guest = { guestId: string; displayName: string; trusted?: boolean };
	type RoleResponse = { guestId: string; displayName: string; trusted: boolean };
	type HostCommand = {
		id: number;
		guestId: string;
		displayName: string;
		action: 'play' | 'pause' | 'next' | 'previous' | 'seek' | 'playTrack' | 'queueTrack' | 'move';
		trackId?: number;
		toIndex?: number;
		positionSecs?: number;
		createdAt: number;
	};
	type TrackRequest = { requestId: string; trackId: number; title: string; artist: string; guestId: string; displayName: string };
	type Publication = { state: PlaybackUpdate; sentAt: number };
	type ConfirmAction = { kind: 'guest' | 'request'; id: string } | null;

	const HEARTBEAT = 4000;
	const THROTTLE = 500;
	const RETRY_DELAY = 2000;
	const MAX_QUEUE = 1000;

	let room = $state<Room | null>(null);
	let busy = $state(false);
	let confirmEnd = $state(false);
	let confirmAction = $state<ConfirmAction>(null);
	let guests = $state<Guest[]>([]);
	let trackRequests = $state<TrackRequest[]>([]);
	let roleBusy = $state<{ guestId: string; trusted: boolean } | null>(null);
	let roleError = $state('');
	let commandPolling = false;
	const handledCommands = new Set<number>();
	let savedRooms = $state<SavedRoom[]>([]);
	let savedLoading = $state(false);
	let savedLoaded = $state(false);
	let savedError = $state('');
	let savedBusy = $state(false);
	let newRoomName = $state('');
	let editingId = $state<string | null>(null);
	let editName = $state('');
	let editError = $state('');
	let deletingId = $state<string | null>(null);
	let endSessionTrigger = $state<HTMLButtonElement | null>(null);
	let confirmEndButton = $state<HTMLButtonElement | null>(null);
	let confirmFocus = $state<HTMLButtonElement | null>(null);
	let triggerRefs: Record<string, HTMLButtonElement | null> = {};
	let moderationLoading = $state(false);
	let moderationLoaded = $state(false);
	let moderationError = $state('');
	let moderationVersion = 0;
	let lastModerationAt = -Infinity;
	let now = $state(0);
	let error = $state('');
	let syncError = $state('');
	let notice = $state('');
	let inviteInput = $state<HTMLInputElement | null>(null);
	let localClockOffset = 0;
	let published: Publication | null = null;
	let lastAttempt = -Infinity;
	let pending: Promise<void> | null = null;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let disposed = false;

	const inviteExpired = $derived(room !== null && now >= room.inviteExpiresAt);
	const roomLink = $derived(room
		? new URL('/listen#' + encodeURIComponent(room.inviteCode), window.location.origin).href
		: '');
	const selection = $derived.by(() => {
		const index = player.index;
		const trackId = player.current?.id ?? null;
		const valid = trackId !== null && player.queue[index]?.id === trackId;
		const start = Math.min(
			Math.floor(Math.max(index, 0) / MAX_QUEUE) * MAX_QUEUE,
			Math.max(0, player.queue.length - MAX_QUEUE)
		);
		return {
			queue: player.queue.slice(start, start + MAX_QUEUE).map((track) => track.id),
			trackId: valid ? trackId : null,
			queueIndex: valid ? index - start : null,
			start
		};
	});

	onMount(() => {
		const heartbeat = setInterval(() => {
			schedulePublish();
			if (performance.now() - lastModerationAt >= 3000) void refreshModeration();
			void pollCommands();
		}, 1000);
		return () => {
			disposed = true;
			clearInterval(heartbeat);
			clearTimeout(timer);
		};
	});

	$effect(() => {
		if (visible) void loadSavedRooms();
	});

	$effect(() => {
		if (room) {
			const state = playback();
			schedulePublish(state);
		}
	});

	class HostRequestError extends Error {
		readonly status: number;

		constructor(message: string, status: number) {
			super(message);
			this.status = status;
		}
	}

	async function hostRequest<T>(path: string, method: string, body?: unknown): Promise<T> {
		const controller = new AbortController();
		const timeout = setTimeout(() => controller.abort(), 8000);
		try {
			const response = await fetch('/api/listening/rooms' + path, {
				method,
				credentials: 'same-origin',
				cache: 'no-store',
				signal: controller.signal,
				headers: body !== undefined
					? { 'X-Hitori-CSRF': '1', 'Content-Type': 'application/json' }
					: method === 'GET' ? undefined : { 'X-Hitori-CSRF': '1' },
				body: body !== undefined ? JSON.stringify(body) : undefined
			});
			if (response.status === 204) return undefined as T;
			const payload = await response.json().catch(() => null);
			if (!response.ok) {
				throw new HostRequestError(
					typeof payload?.error === 'string' ? payload.error : 'Listening request failed (' + response.status + ').',
					response.status
				);
			}
			if (payload === null) throw new Error('Hitori returned an invalid listening response.');
			return payload as T;
		} finally {
			clearTimeout(timeout);
		}
	}

	function roomPath(id: string) {
		return '/' + encodeURIComponent(id);
	}

	function playback(): PlaybackUpdate {
		const { queue, trackId, queueIndex } = selection;
		return {
			queue,
			trackId,
			queueIndex,
			positionSecs: trackId === null || !Number.isFinite(player.time) ? 0 : Math.max(0, player.time),
			playing: trackId !== null && player.playing && !radioActive
		};
	}

	function needsPublish(state: PlaybackUpdate, sampledAt: number) {
		if (!published) return true;
		const previous = published.state;
		const elapsed = sampledAt - published.sentAt;
		const predicted = previous.positionSecs + (previous.playing ? elapsed / 1000 : 0);
		return elapsed >= HEARTBEAT || previous.trackId !== state.trackId ||
			previous.queueIndex !== state.queueIndex || previous.playing !== state.playing ||
			Math.abs(predicted - state.positionSecs) > (state.playing ? 0.9 : 0.25) ||
			previous.queue.length !== state.queue.length ||
			previous.queue.some((trackId, index) => trackId !== state.queue[index]);
	}

	function clearRoom(message: string) {
		clearTimeout(timer);
		timer = undefined;
		room = null;
		confirmEnd = false;
		confirmAction = null;
		roleBusy = null;
		roleError = '';
		commandPolling = false;
		handledCommands.clear();
		moderationVersion += 1;
		guests = [];
		trackRequests = [];
		moderationError = '';
		moderationLoaded = false;
		lastModerationAt = -Infinity;
		published = null;
		lastAttempt = -Infinity;
		syncError = '';
		notice = message;
	}

	function schedulePublish(state?: PlaybackUpdate) {
		const active = room;
		if (!active || disposed || busy) return;
		const serverNow = Date.now() + localClockOffset;
		now = serverNow;
		if (serverNow >= active.expiresAt) {
			clearRoom('The listening session expired.');
			return;
		}
		if (pending || timer !== undefined) return;
		const sampledAt = performance.now();
		if (!needsPublish(state ?? playback(), sampledAt)) return;

		const earliest = lastAttempt + (syncError ? RETRY_DELAY : THROTTLE);
		timer = setTimeout(() => {
			timer = undefined;
			if (disposed || busy || room?.roomId !== active.roomId) return;
			const update = playback();
			const sentAt = performance.now();
			lastAttempt = sentAt;
			pending = hostRequest(roomPath(active.roomId) + '/state', 'PUT', update)
				.then(() => {
					if (disposed || room?.roomId !== active.roomId) return;
					published = { state: update, sentAt };
					syncError = '';
				})
				.catch((caught) => {
					if (disposed || room?.roomId !== active.roomId) return;
					if (caught instanceof HostRequestError && caught.status === 404) {
						clearRoom('The listening session ended or expired.');
					} else {
						syncError = caught instanceof Error ? caught.message : 'Could not update guest playback.';
					}
				})
				.finally(() => {
					pending = null;
					schedulePublish();
				});
		}, Math.max(0, earliest - sampledAt));
	}

	async function operate(action: () => Promise<void>, onError?: (message: string) => void) {
		if (busy) return;
		busy = true;
		moderationVersion += 1;
		error = '';
		notice = '';
		clearTimeout(timer);
		timer = undefined;
		try {
			await pending;
			if (!disposed) await action();
		} catch (caught) {
			if (!disposed) {
				const message = caught instanceof Error ? caught.message : 'The listening request failed.';
				if (onError) onError(message);
				else error = message;
			}
		} finally {
			if (!disposed) {
				busy = false;
				schedulePublish();
				void refreshModeration();
			}
		}
	}

	function startSession() {
		return operate(async () => {
			const created = await hostRequest<Room>('', 'POST');
			if (disposed) return;
			handledCommands.clear();
			roleError = '';
			localClockOffset = created.state.serverTime - Date.now();
			room = created;
		});
	}

	async function loadSavedRooms(force = false) {
		if (savedLoading || (savedLoaded && !force)) return;
		savedLoading = true;
		savedError = '';
		try {
			const result = await api.savedListeningRooms();
			if (disposed) return;
			savedRooms = result.rooms;
			savedLoaded = true;
		} catch (caught) {
			if (!disposed) savedError = caught instanceof Error ? caught.message : 'Could not load saved rooms.';
		} finally {
			if (!disposed) savedLoading = false;
		}
	}

	async function savedAction(action: () => Promise<void>) {
		if (savedBusy || busy) return;
		savedBusy = true;
		savedError = '';
		error = '';
		notice = '';
		try {
			await action();
		} catch (caught) {
			if (!disposed) savedError = caught instanceof Error ? caught.message : 'The saved room request failed.';
		} finally {
			if (!disposed) savedBusy = false;
		}
	}

	function createSavedRoom(event: SubmitEvent) {
		event.preventDefault();
		const name = newRoomName.trim();
		if (!name) return;
		return savedAction(async () => {
			const created = await api.createSavedListeningRoom({ name });
			if (disposed) return;
			savedRooms = [...savedRooms, created];
			newRoomName = '';
			notice = 'Saved “' + created.name + '”.';
		});
	}

	function beginEdit(saved: SavedRoom) {
		editingId = saved.id;
		editName = saved.name;
		editError = '';
		deletingId = null;
	}

	function saveEdit(event: SubmitEvent, saved: SavedRoom) {
		event.preventDefault();
		const name = editName.trim();
		if (!name) {
			editError = 'Enter a room name.';
			return;
		}
		editError = '';
		return savedAction(async () => {
			const updated = await api.updateSavedListeningRoom(saved.id, { name });
			if (disposed) return;
			savedRooms = savedRooms.map((item) => (item.id === updated.id ? updated : item));
			editingId = null;
			notice = 'Saved room updated.';
		});
	}

	function deleteSavedRoom(saved: SavedRoom) {
		return savedAction(async () => {
			await api.deleteSavedListeningRoom(saved.id);
			if (disposed) return;
			savedRooms = savedRooms.filter((item) => item.id !== saved.id);
			deletingId = null;
			if (editingId === saved.id) editingId = null;
			if (room?.savedRoomId === saved.id) clearRoom('Saved room deleted. The live session ended.');
			else notice = 'Saved room deleted.';
		});
	}

	function startSavedRoom(saved: SavedRoom) {
		if (room && room.savedRoomId !== saved.id) {
			savedError = 'End the current session before starting another saved room.';
			return;
		}
		savedError = '';
		editingId = null;
		return operate(async () => {
			const view = await api.startSavedListeningRoom(saved.id);
			if (disposed) return;
			handledCommands.clear();
			roleError = '';
			localClockOffset = view.state.serverTime - Date.now();
			room = view;
			confirmEnd = false;
			confirmAction = null;
			guests = [];
			trackRequests = [];
			moderationError = '';
			moderationLoaded = false;
			lastModerationAt = -Infinity;
			published = null;
			lastAttempt = -Infinity;
			syncError = '';
			notice = 'Started “' + saved.name + '”. Share the invite link with guests.';
		}, (message) => (savedError = message));
	}

	function renewInvite() {
		const id = room?.roomId;
		if (!id) return;
		return operate(async () => {
			const invite = await hostRequest<Invite>(roomPath(id) + '/invite', 'POST');
			if (disposed || room?.roomId !== id) return;
			room = { ...room, ...invite };
			guests = [];
			trackRequests = [];
			notice = 'New invite created. Previous guests need the new link.';
		});
	}

	async function askEndSession() {
		confirmEnd = true;
		await tick();
		confirmEndButton?.focus();
	}

	async function cancelEndSession() {
		confirmEnd = false;
		await tick();
		endSessionTrigger?.focus();
	}

	async function openConfirm(apply: () => void) {
		confirmAction = null;
		deletingId = null;
		confirmEnd = false;
		apply();
		await tick();
		confirmFocus?.focus();
	}

	async function closeConfirm(key: string, apply: () => void) {
		apply();
		await tick();
		triggerRefs[key]?.focus();
	}

	function endSession() {
		const id = room?.roomId;
		if (!id) return;
		return operate(async () => {
			try {
				await hostRequest<void>(roomPath(id), 'DELETE');
			} catch (caught) {
				if (!(caught instanceof HostRequestError && caught.status === 404)) throw caught;
			}
			if (!disposed) clearRoom('Listening session ended.');
		});
	}

	async function refreshModeration() {
		const id = room?.roomId;
		if (!visible || !id || busy || moderationLoading || disposed) return;
		const version = moderationVersion;
		moderationLoading = true;
		lastModerationAt = performance.now();
		try {
			const [guestList, requestList] = await Promise.all([
				hostRequest<{ guests: Guest[] }>(roomPath(id) + '/guests', 'GET'),
				hostRequest<{ requests: TrackRequest[] }>(roomPath(id) + '/requests', 'GET')
			]);
			if (disposed || version !== moderationVersion || room?.roomId !== id) return;
			guests = guestList.guests;
			trackRequests = requestList.requests;
			moderationError = '';
			moderationLoaded = true;
		} catch (caught) {
			if (!disposed && version === moderationVersion) {
				moderationError = caught instanceof Error ? caught.message : 'Could not load room activity.';
			}
		} finally {
			moderationLoading = false;
		}
	}

	function kickGuest(guest: Guest) {
		const id = room?.roomId;
		if (!id) return;
		return operate(async () => {
			await hostRequest<void>(roomPath(id) + '/guests/' + encodeURIComponent(guest.guestId), 'DELETE');
			if (disposed) return;
			guests = guests.filter((item) => item.guestId !== guest.guestId);
			confirmAction = null;
			notice = guest.displayName + ' was removed.';
		});
	}

	function setGuestTrusted(guest: Guest, trusted: boolean) {
		const id = room?.roomId;
		if (!id) return;
		roleError = '';
		return operate(async () => {
			roleBusy = { guestId: guest.guestId, trusted };
			try {
				const updated = await hostRequest<RoleResponse>(
					roomPath(id) + '/guests/' + encodeURIComponent(guest.guestId),
					'PATCH',
					{ trusted }
				);
				if (disposed || room?.roomId !== id) return;
				guests = guests.map((item) => (
					item.guestId === updated.guestId ? { ...item, trusted: updated.trusted } : item
				));
				notice = (updated.displayName || guest.displayName) + (updated.trusted ? ' is now a DJ.' : ' is no longer a DJ.');
			} catch (caught) {
				if (!disposed) roleError = caught instanceof Error ? caught.message : 'Could not update the guest role.';
			} finally {
				roleBusy = null;
			}
		});
	}

	async function pollCommands() {
		const id = room?.roomId;
		if (!id || disposed || commandPolling || busy) return;
		commandPolling = true;
		try {
			const result = await hostRequest<{ commands: HostCommand[] }>(roomPath(id) + '/commands', 'GET');
			if (disposed || room?.roomId !== id) return;
			const commands = [...result.commands].sort((a, b) => a.id - b.id);
			if (!commands.length) return;
			let applied = false;
			const acked: number[] = [];
			for (const command of commands) {
				if (disposed || room?.roomId !== id) return;
				if (!handledCommands.has(command.id)) {
					handledCommands.add(command.id);
					try {
						if (await applyCommand(command)) applied = true;
					} catch {
						// A failed local command is acknowledged so it cannot replay.
					}
				}
				acked.push(command.id);
			}
			if (acked.length) {
				try {
					await hostRequest<void>(roomPath(id) + '/commands/ack', 'POST', { ids: acked });
				} catch {
					// The handled set suppresses replay; the next poll re-acks.
				}
			}
			if (applied && !disposed && room?.roomId === id) {
				published = null;
				lastAttempt = -Infinity;
				schedulePublish();
			}
		} catch {
			// Commands are best-effort; the next one-second tick retries.
		} finally {
			commandPolling = false;
		}
	}

	async function applyCommand(command: HostCommand): Promise<boolean> {
		switch (command.action) {
			case 'play':
				await player.play();
				return true;
			case 'pause':
				player.pause();
				return true;
			case 'next':
				await player.next();
				return true;
			case 'previous':
				await player.previous();
				return true;
			case 'seek':
				if (typeof command.positionSecs !== 'number' || !Number.isFinite(command.positionSecs)) return false;
				player.seek(command.positionSecs);
				return true;
			case 'playTrack': {
				if (command.trackId == null) return false;
				if (await player.playTrackInQueue(command.trackId)) return true;
				const playable = await api.track(command.trackId);
				if (disposed) return false;
				player.addToQueue(playable);
				return player.playTrackInQueue(command.trackId);
			}
			case 'queueTrack': {
				if (command.trackId == null) return false;
				if (player.queue.some((track) => track.id === command.trackId)) return true;
				const queued = await api.track(command.trackId);
				if (disposed) return false;
				if (!player.queue.some((track) => track.id === queued.id)) player.addToQueue(queued);
				return true;
			}
			case 'move':
				if (command.trackId == null || command.toIndex == null) return false;
				if (command.toIndex < 0 || command.toIndex >= selection.queue.length) return false;
				if (!selection.queue.includes(command.trackId)) return false;
				return player.moveQueueItem(command.trackId, selection.start + command.toIndex);
			default:
				return false;
		}
	}

	function resolveRequest(request: TrackRequest, action: 'approve' | 'dismiss') {
		const id = room?.roomId;
		if (!id) return;
		return operate(async () => {
			// Resolve the playable track before the server commits the approval.
			const track = action === 'approve' ? await api.track(request.trackId) : null;
			if (disposed) return;
			const result = await hostRequest<{ trackId: number } | undefined>(
				roomPath(id) + '/requests/' + encodeURIComponent(request.requestId) + '/' + action,
				'POST'
			);
			if (disposed) return;
			if (track) {
				if (result?.trackId !== track.id) throw new Error('Hitori returned an unexpected approved track.');
				const update = playback();
				const alreadyQueued = update.queue.includes(track.id);
				if (!alreadyQueued && update.queue.length >= MAX_QUEUE) {
					throw new Error('The host queue publishes 1,000 tracks, so this request stays pending. Shorten the queue and approve again.');
				}
				const next = alreadyQueued ? update : { ...update, queue: [...update.queue, track.id] };
				const sentAt = performance.now();
				await publishApproval(id, request.requestId, next);
				if (disposed || room?.roomId !== id) return;
				if (!player.queue.some((item) => item.id === track.id)) player.addToQueue(track);
				published = { state: next, sentAt };
				notice = alreadyQueued ? 'Request accepted. The track is already in the queue.' : track.title + ' added to the queue.';
			} else {
				notice = 'Request declined.';
			}
			trackRequests = trackRequests.filter((item) => item.requestId !== request.requestId);
			confirmAction = null;
		});
	}

	// A lost response can leave the server's decision committed while the local
	// queue was never updated. Re-sending the same approvedRequestId is safe:
	// the server returns the published state without bumping the queue revision.
	async function publishApproval(id: string, requestId: string, state: PlaybackUpdate) {
		for (let attempt = 0; ; attempt += 1) {
			try {
				await hostRequest(roomPath(id) + '/state', 'PUT', { ...state, approvedRequestId: requestId });
				return;
			} catch (caught) {
				const retryable = !(caught instanceof HostRequestError) || caught.status >= 500;
				if (!retryable || attempt >= 1 || disposed) throw caught;
				await new Promise((resolve) => setTimeout(resolve, 600));
			}
		}
	}

	async function copyInvite() {
		if (!roomLink || inviteExpired || busy) return;
		try {
			await navigator.clipboard.writeText(roomLink);
			notice = 'Invite link copied.';
		} catch {
			inviteInput?.focus();
			inviteInput?.select();
			notice = 'Copy the selected link to share it.';
		}
	}
</script>

{#snippet savedRoomsPanel()}
	<section class="savedrooms" aria-labelledby="saved-rooms-title">
		<div class="savedhead">
			<h3 id="saved-rooms-title">Saved rooms</h3>
			{#if savedLoading}<span class="muted" role="status">Loading…</span>{/if}
		</div>
		{#if savedError}
			<div class="notice" role="alert">
				<p>{savedError}</p>
				<button class="textbtn" type="button" onclick={() => loadSavedRooms(true)} disabled={savedLoading}>Retry</button>
			</div>
		{/if}
		<form class="savednew" onsubmit={createSavedRoom}>
			<label>
				New room name
				<input bind:value={newRoomName} maxlength="60" placeholder="e.g. Sunday listening" required />
			</label>
			<button class="tonal" type="submit" disabled={busy || savedBusy || !newRoomName.trim()}>Save room</button>
		</form>
		{#if savedRooms.length}
			<ul class="savedlist">
				{#each savedRooms as saved (saved.id)}
					<li>
						{#if editingId === saved.id}
							<form class="savededit" onsubmit={(event) => saveEdit(event, saved)}>
								<label>
									Room name
									<input bind:value={editName} maxlength="60" required />
								</label>
								{#if editError}<p class="notice" role="alert">{editError}</p>{/if}
								<div class="room-actions">
									<button class="textbtn" type="button" onclick={() => (editingId = null)} disabled={savedBusy}>Cancel</button>
									<button class="tonal" type="submit" disabled={busy || savedBusy || !editName.trim()}>Save changes</button>
								</div>
							</form>
						{:else}
							<div class="savedname">
								<strong>{saved.name}</strong>
								{#if room !== null && room.savedRoomId !== saved.id}
									<small class="savedreason">End the current session to start this room.</small>
								{/if}
								{#if room?.savedRoomId === saved.id}<span class="pill accent">Live</span>{/if}
							</div>
							{#if deletingId === saved.id}
								<div class="savedactions">
									<span class="muted">{room?.savedRoomId === saved.id ? 'Delete the saved room? This ends its live session.' : 'Delete this saved room?'}</span>
									<button bind:this={confirmFocus} class="textbtn end-session" type="button" onclick={() => deleteSavedRoom(saved)} disabled={savedBusy}>Delete</button>
									<button class="textbtn" type="button" onclick={() => void closeConfirm('delete:' + saved.id, () => (deletingId = null))} disabled={savedBusy}>Cancel</button>
								</div>
							{:else}
								<div class="savedactions">
									<button
										class="tonal"
										type="button"
										onclick={() => startSavedRoom(saved)}
										disabled={busy || savedBusy || (room !== null && room.savedRoomId !== saved.id)}
										title={room !== null && room.savedRoomId !== saved.id ? 'End the current session first' : undefined}
									>{room?.savedRoomId === saved.id ? 'Reopen' : 'Start'}</button>
									<button class="textbtn" type="button" onclick={() => beginEdit(saved)} disabled={busy || savedBusy}>Edit</button>
									<button
										bind:this={triggerRefs['delete:' + saved.id]}
										class="textbtn end-session"
										type="button"
										onclick={() => void openConfirm(() => (deletingId = saved.id))}
										disabled={busy || savedBusy}
									>Delete</button>
								</div>
							{/if}
						{/if}
					</li>
				{/each}
			</ul>
		{:else if savedLoaded && !savedLoading}
			<p class="muted">No saved rooms yet.</p>
		{/if}
	</section>
{/snippet}

{#snippet roomPanel()}
	<div class="room-controls">
		{#if !room}{@render savedRoomsPanel()}{/if}
		{#if room}
			{#if syncError}
				<p class="notice" role="status">Reconnecting guest playback. {syncError}</p>
			{:else}
				<p class="muted">Guests can listen to your library queue from the invite link.</p>
			{/if}

			{#if inviteExpired}
				<p>The invite link expired. Creating a new link disconnects current guests.</p>
			{:else}
				<label>
					Invite link
					<input bind:this={inviteInput} value={roomLink} readonly spellcheck={false} />
				</label>
				<p class="muted">Link expires {new Date(room.inviteExpiresAt).toLocaleString()}.</p>
			{/if}
			<div class="room-actions">
				{#if inviteExpired}
					<button type="button" class="filled" onclick={renewInvite} disabled={busy}>Create new invite</button>
				{:else}
					<button type="button" class="filled" onclick={copyInvite} disabled={busy}>Copy invite</button>
				{/if}
			</div>
			{#if moderationError}
				<div class="notice" role="alert">
					<p>{moderationError}</p>
					<button type="button" class="textbtn" onclick={refreshModeration} disabled={moderationLoading || busy}>Retry</button>
				</div>
			{:else if !moderationLoaded}
				<p class="muted" role="status">Loading room activity…</p>
			{/if}
			{#if moderationLoaded}
				<section class="moderation" aria-label="Guests">
					<h3>Guests ({guests.length})</h3>
					<p class="muted djhelper">DJs can play/pause, skip, reorder, and download songs to the host.</p>
					{#if roleError}<p class="notice" role="alert">{roleError}</p>{/if}
					{#if guests.length}
						<ul>
							{#each guests as guest (guest.guestId)}
								<li class="guestrow">
									<div class="guestmain">
										<strong>{guest.displayName}</strong>
										{#if guest.trusted}<span class="pill accent">DJ</span>{/if}
									</div>
									<div class="moderation-actions guestactions">
										{#if guest.trusted}
											<button
												class="textbtn rolebtn"
												type="button"
												aria-busy={roleBusy?.guestId === guest.guestId}
												onclick={() => setGuestTrusted(guest, false)}
												disabled={busy}
											>{roleBusy?.guestId === guest.guestId ? 'Removing DJ…' : 'Remove DJ'}</button>
										{:else}
											<button
												class="tonal rolebtn"
												type="button"
												aria-busy={roleBusy?.guestId === guest.guestId}
												onclick={() => setGuestTrusted(guest, true)}
												disabled={busy}
											>{roleBusy?.guestId === guest.guestId ? 'Making DJ…' : 'Make DJ'}</button>
										{/if}
										{#if confirmAction?.kind === 'guest' && confirmAction.id === guest.guestId}
											<button class="textbtn" type="button" onclick={() => void closeConfirm('guest:' + guest.guestId, () => (confirmAction = null))} disabled={busy}>Cancel</button>
											<button bind:this={confirmFocus} class="textbtn end-session" type="button" onclick={() => kickGuest(guest)} disabled={busy} aria-label={'Confirm removing ' + guest.displayName}>Remove guest</button>
										{:else}
											<button bind:this={triggerRefs['guest:' + guest.guestId]} class="textbtn end-session" type="button" onclick={() => void openConfirm(() => (confirmAction = { kind: 'guest', id: guest.guestId }))} disabled={busy} aria-label={'Remove ' + guest.displayName + ' from room'}>Remove guest</button>
										{/if}
									</div>
								</li>
							{/each}
						</ul>
					{:else}
						<p class="muted">No guests have joined.</p>
					{/if}
				</section>
				<section class="moderation" aria-label="Pending track requests">
					<h3>Pending requests ({trackRequests.length})</h3>
					{#if trackRequests.length}
						<ul>
							{#each trackRequests as request (request.requestId)}
								<li>
									<div><strong>{request.title}</strong><small class="muted">{request.artist} · Requested by {request.displayName}</small></div>
									<div class="moderation-actions">
										{#if confirmAction?.kind === 'request' && confirmAction.id === request.requestId}
											<button class="textbtn" type="button" onclick={() => void closeConfirm('request:' + request.requestId, () => (confirmAction = null))} disabled={busy}>Cancel</button>
											<button bind:this={confirmFocus} class="textbtn end-session" type="button" onclick={() => resolveRequest(request, 'dismiss')} disabled={busy} aria-label={'Confirm declining request for ' + request.title}>Decline request</button>
										{:else}
											<button class="textbtn danger" type="button" onclick={() => void openConfirm(() => (confirmAction = { kind: 'request', id: request.requestId }))} disabled={busy} aria-label={'Decline request for ' + request.title}>Decline</button>
											<button class="tonal" type="button" onclick={() => resolveRequest(request, 'approve')} disabled={busy} aria-label={'Approve request for ' + request.title}>Approve</button>
										{/if}
									</div>
								</li>
							{/each}
						</ul>
					{:else}
						<p class="muted">No pending requests.</p>
					{/if}
				</section>
			{/if}
			<div class="room-end">
				{#if confirmEnd}
					<p role="status">Ending the room disconnects all guests and invalidates the invite.</p>
					<div class="room-actions">
						<button class="textbtn" type="button" onclick={() => void cancelEndSession()} onkeydown={(event) => { if (event.key === 'Escape') void cancelEndSession(); }} disabled={busy}>Cancel</button>
						<button bind:this={confirmEndButton} class="textbtn end-session" type="button" onclick={endSession} onkeydown={(event) => { if (event.key === 'Escape') void cancelEndSession(); }} disabled={busy}>End room for everyone</button>
					</div>
				{:else}
					<button bind:this={endSessionTrigger} class="textbtn end-session" type="button" onclick={() => void askEndSession()} disabled={busy}>End session</button>
				{/if}
			</div>
		{:else}
			<p class="muted">Prefer not to save a room? Start a one-off session.</p>
			<div class="room-actions">
				<button type="button" class="textbtn" onclick={startSession} disabled={busy}>
					{busy ? 'Starting…' : 'Start one-off session'}
				</button>
			</div>
		{/if}
		{#if room}{@render savedRoomsPanel()}{/if}
		{#if error}<p class="notice" role="alert">{error}</p>{/if}
		{#if notice}<p class="muted" role="status">{notice}</p>{/if}
	</div>
{/snippet}

{@render children(roomPanel)}

<style>
	.room-controls {
		display: grid;
		gap: 12px;
	}

	p { margin: 0; }

	.room-controls input {
		width: 100%;
		min-height: 44px;
		padding: 8px;
		background: var(--surface-low);
		color: var(--text);
		border: 1px solid var(--line-strong);
		border-radius: 8px;
	}

	.savedrooms { display: grid; gap: 8px; border-bottom: 1px solid var(--line); padding-bottom: 10px; }
	.savedhead { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; }
	.savedhead h3 { font-size: 14px; margin: 0; }
	.savednew { display: flex; align-items: flex-end; flex-wrap: wrap; gap: 8px; }
	.savednew label { flex: 1 1 180px; }
	.savedrooms button { min-height: 44px; }
	.savedlist { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
	.savedlist li { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 6px; padding: 6px 0; border-bottom: 1px solid var(--line); }
	.savedname { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; min-width: 0; overflow-wrap: anywhere; }
	.savedname small { flex-basis: 100%; }
	.savedname .savedreason { color: var(--warn); font-size: 10.5px; }
	.savedactions { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: 6px; }
	.savededit { display: grid; flex: 1 1 100%; gap: 6px; }

	.room-actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		justify-content: flex-end;
	}

	.room-actions button { min-height: 44px; }
	.room-end { border-top: 1px solid var(--line); padding-top: 8px; }
	.room-end button { min-height: 44px; }
	.end-session { color: var(--danger); }
	.moderation h3 { font-size: 14px; margin: 0 0 6px; }
	.moderation ul { margin: 0; padding: 0; list-style: none; }
	.moderation li { display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 6px; padding: 4px 0; border-bottom: 1px solid var(--line); overflow-wrap: anywhere; }
	.moderation small { display: block; }
	.moderation-actions { display: flex; flex-wrap: wrap; gap: 6px; }
	.moderation button { min-height: 44px; }
	.djhelper { font-size: 11px; margin: 0 0 6px; }
	.guestmain { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; min-width: 0; overflow-wrap: anywhere; }
	.guestmain strong { min-width: 0; overflow-wrap: anywhere; }
	.rolebtn { min-width: 104px; }
	@media (max-width: 480px) {
		.moderation .guestrow { flex-direction: column; align-items: stretch; }
		.guestactions { justify-content: flex-end; }
	}
</style>
