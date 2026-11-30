<script lang="ts">
	import { X } from 'lucide-svelte';

	let {
		tags = $bindable<string[]>([]),
		suggestions = [],
		label = 'Tags',
		placeholder = 'Add a tag…',
		ariaLabel = label,
		maxSuggestions = 12
	}: {
		tags?: string[];
		suggestions?: string[];
		label?: string;
		placeholder?: string;
		ariaLabel?: string;
		maxSuggestions?: number;
	} = $props();

	let draft = $state('');
	let field = $state<HTMLDivElement | null>(null);

	const pickable = $derived.by(() => {
		const needle = draft.trim().toLowerCase();
		const seen = new Set(tags.map((tag) => tag.toLowerCase()));
		return suggestions
			.filter((tag) => tag && !seen.has(tag.toLowerCase()))
			.filter((tag) => !needle || tag.toLowerCase().includes(needle))
			.slice(0, maxSuggestions);
	});

	function add(raw: string) {
		const value = raw.trim();
		if (!value) return;
		if (!tags.some((tag) => tag.toLowerCase() === value.toLowerCase())) tags = [...tags, value];
		draft = '';
	}

	function remove(tag: string) {
		tags = tags.filter((item) => item !== tag);
	}

	function keydown(event: KeyboardEvent) {
		if (event.key === 'Enter' || event.key === ',') {
			event.preventDefault();
			add(draft);
		} else if (event.key === 'Backspace' && !draft && tags.length) {
			event.preventDefault();
			remove(tags[tags.length - 1]);
		}
	}

	// Commit a half-typed tag when focus leaves the field, but not when the user
	// clicks a chip, suggestion, or the form buttons (backspace/Enter already work).
	function focusout(event: FocusEvent) {
		const next = event.relatedTarget as Node | null;
		if (next && field?.contains(next)) return;
		if (draft.trim()) add(draft);
	}
</script>

<div class="tagfield" bind:this={field} onfocusout={focusout}>
	<span class="tagfield-label">{label}</span>
	<div class="tagchips editor" role="group" aria-label={label}>
		{#each tags as tag (tag)}
			<span class="tagchip">
				<span class="tagchiptext">{tag}</span>
				<button
					type="button"
					onclick={() => remove(tag)}
					aria-label={`Remove tag ${tag}`}
					title={`Remove ${tag}`}
				>
					<X size={10} />
				</button>
			</span>
		{/each}
		<input
			class="taginput-wrap"
			bind:value={draft}
			onkeydown={keydown}
			placeholder={tags.length ? '' : placeholder}
			aria-label={ariaLabel}
			autocomplete="off"
			spellcheck="false"
		/>
	</div>
	{#if pickable.length}
		<div class="tag-suggestions" aria-label="Tag suggestions">
			{#each pickable as tag (tag)}
				<button
					class="tagsuggest"
					type="button"
					onclick={() => add(tag)}
					aria-label={`Add tag ${tag}`}
				>
					{tag}
				</button>
			{/each}
		</div>
	{/if}
</div>
