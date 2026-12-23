<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- An immediate on/off setting: label left, switch right, the whole row clickable. Checkboxes
     are for submitted forms. -->
<script lang="ts">
	interface Props {
		label: string;
		hint?: string;
		checked: boolean;
		change: (on: boolean) => void;
		testid?: string;
	}

	let { label, hint, checked, change, testid }: Props = $props();
</script>

<label class="row">
	<span class="row__text">
		{label}
		{#if hint}<small>{hint}</small>{/if}
	</span>
	<input
		type="checkbox"
		role="switch"
		class="switch"
		data-testid={testid}
		{checked}
		onchange={(event) => change(event.currentTarget.checked)}
	/>
</label>
