<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Invitation link panel, shown on request. -->
<script lang="ts">
	import { locale } from '#lib/i18n/index.svelte.ts';

	interface Props {
		link: string;
		copied: boolean;
		/** Opened over a call, whose stage is always dark. */
		onStage: boolean;
		copy: () => void;
	}

	let { link, copied, onStage, copy }: Props = $props();
	const m = $derived(locale.m);
</script>

<div
	class={['menu menu--middle', onStage && 'stage']}
	id="invite"
	popover
	role="dialog"
	aria-labelledby="invite-title"
>
	<h2 id="invite-title">{m.invite.title}</h2>
	<p class="muted small">{m.invite.note}</p>
	<input
		class="field"
		data-testid="invitation"
		aria-label={m.common.invitationLink}
		readonly
		value={link}
		onfocus={(event) => event.currentTarget.select()}
	/>
	<button type="button" class="button button--primary" onclick={copy}>
		{copied ? m.invite.copied : m.invite.copy}
	</button>
</div>
