<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Waiting for admission; nothing is said about who is inside. -->
<script lang="ts">
	import { locale } from '#lib/i18n/index.svelte.ts';
	import type { Trouble } from './texts.ts';

	let { closed, troubles, leave }: { closed: boolean; troubles: Trouble[]; leave: () => void } =
		$props();
	const m = $derived(locale.m.waiting);
</script>

<header class="top"><span class="brand">Quorum</span></header>
<main class="center" id="main" tabindex="-1">
	<h1>{m.heading}</h1>
	<p class="muted">{closed ? m.organizerSees : m.memberSees}</p>
	{#each troubles as trouble (trouble.code)}
		<p class="notice" role="alert" data-testid="problem" data-problem={trouble.code}>
			{trouble.text}
		</p>
	{/each}
	<button type="button" class="button" data-testid="leave" onclick={leave}>{m.stop}</button>
</main>
