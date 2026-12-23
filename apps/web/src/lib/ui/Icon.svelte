<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script lang="ts">
	import { icons, type IconName } from './icons.ts';

	let { name }: { name: IconName } = $props();
</script>

<svg class="sign" aria-hidden="true" viewBox="0 0 256 256"><path d={icons[name]} /></svg>
