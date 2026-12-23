<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Short device list above a key's arrow: one group per kind with the current one checked, and
     a settings link. It scrolls rather than exceed the space above the arrow. -->
<script lang="ts">
	import { deviceName, type Device, type DeviceKind } from '#lib/call/devices.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import Icon from './Icon.svelte';

	interface Group {
		legend: string;
		/** Radio group name and label, used by test rigs. */
		name: string;
		kind: DeviceKind;
		devices: Device[];
		chosen: string;
		choose: (id: string) => void;
	}

	interface Props {
		id: string;
		label: string;
		groups: Group[];
		/** Shown only while the key is off. */
		whileOff?: string;
		/** Always shown. */
		notes?: string[];
		section: 'sound' | 'video';
		settings: (section: 'sound' | 'video') => void;
	}

	let { id, label, groups, whileOff, notes = [], section, settings }: Props = $props();
	const m = $derived(locale.m);

	/** Toggle event of an opening list. */
	type Opening = ToggleEvent & { currentTarget: EventTarget & HTMLDivElement };

	const opener = () => document.querySelector(`[popovertarget="${id}"]`);

	/** Positioned above the arrow before showing, so no frame overlaps it. */
	function before(event: Opening) {
		if (event.newState !== 'open') return;
		const key = opener();
		if (!key) return;
		const top = key.getBoundingClientRect().top;
		event.currentTarget.style.bottom = `${innerHeight - top + 8}px`;
		event.currentTarget.style.maxHeight = `${top - 16}px`;
	}

	/** Horizontal position, once the width is known. */
	function after(event: Opening) {
		const list = event.currentTarget;
		const key = opener();
		if (event.newState !== 'open' || !key) return;
		const at = key.getBoundingClientRect();
		const left = at.left + at.width / 2 - list.offsetWidth / 2;
		list.style.left = `${Math.max(8, Math.min(left, innerWidth - list.offsetWidth - 8))}px`;
		list.style.translate = 'none';
	}
</script>

<div
	class="menu menu--devices"
	{id}
	data-testid={id}
	popover
	role="dialog"
	aria-label={label}
	onbeforetoggle={before}
	ontoggle={after}
>
	{#each groups as group (group.name)}
		<fieldset class="devices__kind">
			<legend>{group.legend}</legend>
			{#each group.devices as device (device.id)}
				<label class="choice">
					<input
						type="radio"
						name={group.name}
						data-testid="{group.name}-option"
						checked={device.id === group.chosen}
						onchange={() => group.choose(device.id)}
					/>
					<Icon name="check" /><span>{deviceName(device, group.kind, m.devices)}</span>
				</label>
			{/each}
		</fieldset>
	{/each}
	{#each notes as note (note)}
		<p class="devices__note muted small">{note}</p>
	{/each}
	{#if whileOff}
		<p class="devices__note devices__note--off muted small">{whileOff}</p>
	{/if}
	<div class="devices__more menu__items">
		<button
			type="button"
			data-testid="{id}-settings"
			popovertarget={id}
			popovertargetaction="hide"
			onclick={() => settings(section)}
		>
			<Icon name="gear-six" /><span>
				{section === 'sound' ? m.toggles.soundSettings : m.toggles.videoSettings}
			</span>
		</button>
	</div>
</div>
