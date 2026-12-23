<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Theme and language dialog, opened from the first screen. -->
<script lang="ts">
	import { locale } from '#lib/i18n/index.svelte.ts';
	import General from './General.svelte';
	import Icon from './Icon.svelte';

	const m = $derived(locale.m);
	let dialog = $state<HTMLDialogElement>();
	let returnTo: HTMLElement | null = null;

	/** Opens it; closing restores focus. */
	export function open() {
		const now = document.activeElement;
		returnTo = now instanceof HTMLElement ? now : null;
		if (dialog && !dialog.open) dialog.showModal();
	}

	function outside(event: MouseEvent & { currentTarget: EventTarget & HTMLDialogElement }) {
		// Keyboard presses on inner keys also report clicks at (0, 0), so only clicks on the dialog
		// itself count as outside.
		if (event.target !== event.currentTarget) return;
		const box = event.currentTarget.getBoundingClientRect();
		const inside =
			event.clientX >= box.left &&
			event.clientX <= box.right &&
			event.clientY >= box.top &&
			event.clientY <= box.bottom;
		if (!inside) event.currentTarget.close();
	}
</script>

<dialog
	class="sheet"
	id="appearance"
	data-testid="appearance-window"
	aria-labelledby="appearance-title"
	bind:this={dialog}
	onclose={() => returnTo?.focus()}
	onclick={outside}
>
	<div class="sheet__head">
		<h2 id="appearance-title">{m.general.title}</h2>
		<button
			type="button"
			class="icon icon--plain"
			data-testid="appearance-close"
			aria-label={m.common.close}
			title={m.common.close}
			onclick={() => dialog?.close()}
		>
			<Icon name="x" />
		</button>
	</div>
	<div class="tabpanel">
		<General />
	</div>
</dialog>
