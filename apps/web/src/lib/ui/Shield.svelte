<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- The one statement of what is and is not protected (docs/THREAT_MODEL.md). -->
<script lang="ts">
	import { locale } from '#lib/i18n/index.svelte.ts';
	import Icon from './Icon.svelte';

	const m = $derived(locale.m.shield);
</script>

<button
	type="button"
	class="icon icon--plain"
	popovertarget="shield"
	aria-label={m.label}
	title={m.label}
>
	<Icon name="lock-simple" />
</button>
<div class="menu menu--top" id="shield" popover role="dialog" aria-label={m.label}>
	<p>{m.protects}</p>
	<p class="muted small">{m.limits}</p>
</div>
