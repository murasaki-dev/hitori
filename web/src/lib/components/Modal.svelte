<script lang="ts">
	import type { Snippet } from 'svelte';
	import { X } from 'lucide-svelte';

	let {
		open = false,
		title = '',
		onclose,
		wide = false,
		narrow = false,
		bare = false,
		cls = '',
		children
	}: {
		open?: boolean;
		title?: string;
		onclose: () => void;
		wide?: boolean;
		narrow?: boolean;
		bare?: boolean;
		cls?: string;
		children: Snippet;
	} = $props();

	let dialog = $state<HTMLDivElement | null>(null);

	$effect(() => {
		if (open) {
			const timer = setTimeout(() => dialog?.focus(), 20);
			return () => clearTimeout(timer);
		}
	});

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.stopPropagation();
			onclose();
		}
	}
</script>

{#if open}
	<div class="modal-layer">
		<button class="modal-scrim" type="button" aria-label="Close dialog" onclick={onclose}></button>
		<div
			class="modal {cls}"
			class:wide
			class:narrow
			role="dialog"
			aria-modal="true"
			aria-label={title || 'Dialog'}
			tabindex="-1"
			bind:this={dialog}
			onkeydown={onkeydown}
		>
			{#if !bare}
				<div class="modalhead">
					<h2>{title}</h2>
					<button class="iconbtn" type="button" onclick={onclose} aria-label="Close dialog">
						<X size={17} />
					</button>
				</div>
			{/if}
			{@render children()}
		</div>
	</div>
{/if}
