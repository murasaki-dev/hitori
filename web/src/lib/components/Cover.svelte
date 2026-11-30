<script lang="ts">
	let {
		src = null,
		alt = '',
		cls = '',
		loading = 'lazy'
	}: { src?: string | null; alt?: string; cls?: string; loading?: 'lazy' | 'eager' } = $props();

	let failed = $state(false);

	$effect(() => {
		void src;
		failed = false;
	});
</script>

<img
	class={cls}
	src={failed || !src ? '/default-cover.svg' : src}
	{alt}
	{loading}
	onerror={() => (failed = true)}
/>
