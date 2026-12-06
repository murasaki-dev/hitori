<script lang="ts">
	import { onMount, type Snippet } from 'svelte';
	import { SESSION_UNAUTHORIZED_EVENT } from '$lib/stores/api';

	type AuthStatus = { needsSetup: boolean; authenticated: boolean };

	let { children }: { children: Snippet<[() => Promise<void>, boolean, string]> } = $props();
	let status = $state<AuthStatus | null>(null);
	let checking = $state(true);
	let submitting = $state(false);
	let signingOut = $state(false);
	let statusError = $state('');
	let formError = $state('');
	let signOutError = $state('');
	let setupCode = $state('');
	let username = $state('');
	let password = $state('');

	onMount(() => {
		let rechecking = false;
		let active = true;

		async function verifySession() {
			if (!status?.authenticated || rechecking || signingOut) return;
			rechecking = true;
			try {
				const result = await authRequest('status');
				// Provider errors can also use 401. Reload only if the session is gone.
				if (active && status?.authenticated && !signingOut && result?.authenticated === false) {
					window.location.reload();
					return;
				}
			} catch {
				// A failed status request does not show that the session has expired.
			}
			rechecking = false;
		}

		window.addEventListener(SESSION_UNAUTHORIZED_EVENT, verifySession);
		void checkStatus();
		return () => {
			active = false;
			window.removeEventListener(SESSION_UNAUTHORIZED_EVENT, verifySession);
		};
	});

	async function authRequest(action: 'status' | 'login' | 'setup' | 'logout', body?: Record<string, string>) {
		const response = await fetch('/api/auth/' + action, {
			cache: 'no-store',
			credentials: 'same-origin',
			...(body && {
				method: 'POST',
				headers: { 'Content-Type': 'application/json', 'X-Hitori-CSRF': '1' },
				body: JSON.stringify(body)
			})
		});
		const payload = await response.json().catch(() => null);
		if (!response.ok) {
			throw new Error(typeof payload?.error === 'string' && payload.error
				? payload.error
				: 'Account request failed (' + response.status + ').');
		}
		return payload;
	}

	async function checkStatus() {
		checking = true;
		statusError = '';
		try {
			const result = await authRequest('status');
			if (typeof result?.needsSetup !== 'boolean' || typeof result.authenticated !== 'boolean') {
				throw new Error('Hitori returned an invalid account status.');
			}
			status = result;
		} catch (caught) {
			status = null;
			statusError = caught instanceof Error ? caught.message : 'Could not check account status.';
		} finally {
			checking = false;
		}
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (!status || submitting) return;
		submitting = true;
		formError = '';
		const creatingAccount = status.needsSetup;
		const credentials = { username: username.trim(), password };
		try {
			await authRequest(
				creatingAccount ? 'setup' : 'login',
				creatingAccount ? { ...credentials, setupCode: setupCode.trim() } : credentials
			);
			password = '';
			setupCode = '';
			await checkStatus();
			if (status && !status.authenticated) {
				formError = creatingAccount && !status.needsSetup
					? 'Account created. Sign in with your new credentials.'
					: 'Your session could not be verified. Allow cookies for Hitori and try again.';
			}
		} catch (caught) {
			formError = caught instanceof Error ? caught.message : 'Could not sign in.';
		} finally {
			submitting = false;
		}
	}

	async function signOut() {
		if (signingOut) return;
		signingOut = true;
		signOutError = '';
		try {
			await authRequest('logout', {});
			// Discard playback and library data held in browser memory.
			window.location.reload();
		} catch (caught) {
			signOutError = caught instanceof Error ? caught.message : 'Could not sign out.';
			signingOut = false;
		}
	}
</script>

{#if status?.authenticated && !status.needsSetup}
	{@render children(signOut, signingOut, signOutError)}
{:else}
	<main class="account-screen">
		<section class="account-panel" aria-labelledby="account-title">
			<div class="wordmark"><img src="/logo.svg" alt="" width="40" height="40" /> Hitori</div>
			{#if checking}
				<h1 id="account-title" role="status">Checking account status</h1>
			{:else if statusError}
				<h1 id="account-title">Account status unavailable</h1>
				<p class="account-error" role="alert">{statusError}</p>
				<button type="button" class="filled" onclick={checkStatus}>Retry</button>
			{:else if status}
				<h1 id="account-title">{status.needsSetup ? 'Create the administrator account' : 'Sign in'}</h1>
				<form onsubmit={submit} aria-busy={submitting}>
					{#if status.needsSetup}
						<label>
							Setup code
							<input bind:value={setupCode} name="setupCode" autocomplete="off"
								autocapitalize="off" spellcheck={false} aria-describedby="setup-help" required />
							<span id="setup-help" class="muted">Find the setup code in the Hitori server log.</span>
						</label>
					{/if}
					<label>
						Username
						<input bind:value={username} name="username" autocomplete="username"
							autocapitalize="off" spellcheck={false} required />
					</label>
					<label>
						Password
						<input bind:value={password} name="password" type="password"
							autocomplete={status.needsSetup ? 'new-password' : 'current-password'} required />
					</label>
					{#if formError}<p class="account-error" role="alert">{formError}</p>{/if}
					<button class="filled" type="submit" disabled={submitting}>
						{#if submitting}
							{status.needsSetup ? 'Creating account…' : 'Signing in…'}
						{:else}
							{status.needsSetup ? 'Create account' : 'Sign in'}
						{/if}
					</button>
				</form>
			{/if}
		</section>
	</main>
{/if}

<style>
	.account-screen {
		height: 100dvh;
		overflow: auto;
		display: grid;
		place-items: safe center;
		padding: 20px;
	}

	.account-panel {
		width: min(100%, 420px);
		padding: clamp(20px, 6vw, 34px);
		border: 1px solid var(--line-strong);
		border-radius: 20px;
		background: var(--surface-high);
	}

	.wordmark {
		display: flex;
		align-items: center;
		gap: 10px;
		font-size: 18px;
		font-weight: 700;
		margin-bottom: 24px;
	}

	h1 {
		font-size: clamp(22px, 5vw, 28px);
		line-height: 1.2;
		margin: 0 0 18px;
	}

	form, label {
		display: grid;
		gap: 6px;
	}

	form {
		gap: 14px;
	}

	input {
		width: 100%;
		min-height: 44px;
		padding: 8px 10px;
		border: 1px solid var(--line-strong);
		border-radius: 8px;
		background: var(--surface-low);
		color: var(--text);
		font-size: 16px;
	}

	.filled {
		min-height: 44px;
	}

	.account-error {
		margin: 0 0 8px;
		color: var(--danger);
		overflow-wrap: anywhere;
	}
</style>
