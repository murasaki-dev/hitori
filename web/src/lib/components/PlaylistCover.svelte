<script lang="ts">
	let {
		coverUrl = null,
		previews = [],
		alt = ''
	}: { coverUrl?: string | null; previews?: string[]; alt?: string } = $props();

	let failed = $state(false);
	$effect(() => {
		void coverUrl;
		void previews;
		failed = false;
	});

	const cells = $derived(Array.from({ length: 4 }, (_, i) => previews[i % Math.max(1, previews.length)]));
</script>

{#if coverUrl && !failed}
	<div class="playlistcover single">
		<img src={coverUrl} {alt} onerror={() => (failed = true)} />
	</div>
{:else if previews.length === 1}
	<div class="playlistcover single">
		<img src={previews[0]} {alt} />
	</div>
{:else if previews.length > 1}
	<div class="playlistcover">
		{#each cells as source, i}
			<img src={source} alt={i === 0 ? alt : ''} />
		{/each}
	</div>
{:else}
	<div class="playlistcover single">
		<img src="/default-cover.svg" {alt} />
	</div>
{/if}
