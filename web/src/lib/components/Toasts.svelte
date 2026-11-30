<script lang="ts">
	import { AlertTriangle, CheckCircle2, Info, X } from 'lucide-svelte';
	import { toast } from '$lib/stores/toast.svelte';
</script>

<div class="toasts" aria-live="polite" aria-atomic="false">
	{#each toast.items as item (item.id)}
		<div class="toast {item.kind}" role="status">
			{#if item.kind === 'success'}
				<CheckCircle2 size={15} />
			{:else if item.kind === 'error'}
				<AlertTriangle size={15} />
			{:else}
				<Info size={15} />
			{/if}
			<span>{item.message}</span>
			<button type="button" aria-label="Dismiss notification" onclick={() => toast.dismiss(item.id)}>
				<X size={13} />
			</button>
		</div>
	{/each}
</div>
