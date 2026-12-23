<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script lang="ts">
	import type { LayoutProps } from './$types';
	import '#lib/ui/theme.css';
	import { locale } from '#lib/i18n/index.svelte.ts';

	let { children }: LayoutProps = $props();
	const m = $derived(locale.m);

	// The document language, which screen readers use for their voice.
	$effect(() => {
		document.documentElement.lang = locale.code;
	});
	// Browser languages may change while open.
	$effect(() => {
		const refresh = () => locale.refresh();
		addEventListener('languagechange', refresh);
		return () => removeEventListener('languagechange', refresh);
	});

	/** Skip link: focuses the content. */
	function skip(event: MouseEvent) {
		event.preventDefault();
		document.getElementById('main')?.focus();
	}
</script>

<a class="skip" href="#main" onclick={skip}>{m.skip}</a>
{@render children()}
