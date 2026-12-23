<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { remember, takePasted } from '#lib/call/address.ts';
	import { keepOrganizer, newOrganizer } from '#lib/call/organizer.ts';
	import { loadCore } from '#lib/core/index.ts';
	import { Invitation } from '#lib/core/pkg/quorum.js';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import Appearance from '#lib/ui/Appearance.svelte';
	import Icon from '#lib/ui/Icon.svelte';

	const m = $derived(locale.m);

	let closed = $state(false);
	let failed = $state<'core' | 'key' | null>(null);
	let pasted = $state('');
	let refused = $state<'foreign' | 'none' | null>(null);
	let appearance = $state<{ open: () => void }>();

	async function open(event: SubmitEvent) {
		event.preventDefault();
		const found = takePasted(pasted, location.origin);
		refused = found === 'foreign' ? 'foreign' : found === null ? 'none' : null;
		if (found === null || found === 'foreign') return;
		pasted = '';
		await goto(resolve('/r/[room]', { room: found.room }));
	}

	const random = () => crypto.getRandomValues(new Uint8Array(48));

	async function enter(invitation: Invitation) {
		const room = invitation.room();
		// Passed in memory, so secrets are never in this tab's address.
		remember(room, invitation.fragment());
		invitation.free();
		await goto(resolve('/r/[room]', { room }));
	}

	async function create() {
		failed = null;
		const wanted = closed;
		try {
			await loadCore();
		} catch {
			failed = 'core';
			return;
		}
		if (!wanted) return enter(Invitation.fromRandom(random()));
		try {
			const organizer = await newOrganizer();
			const invitation = Invitation.closedFromRandom(random(), organizer.publicKey);
			keepOrganizer(invitation.room(), organizer.seed);
			await enter(invitation);
		} catch {
			failed = 'key';
		}
	}
</script>

<svelte:head>
	<title>{m.titles.start}</title>
</svelte:head>

<header class="top">
	<a class="brand" href={resolve('/')}>Quorum</a>
	<button
		type="button"
		class="icon icon--plain"
		data-testid="appearance-open"
		aria-label={m.start.appearance}
		title={m.start.appearance}
		onclick={() => appearance?.open()}
	>
		<Icon name="gear-six" />
	</button>
</header>
<main class="center" id="main" tabindex="-1">
	<h1>{m.start.heading}</h1>
	<button
		type="button"
		class="button button--primary button--wide"
		data-testid="create"
		onclick={() => void create()}
	>
		{m.start.create}
	</button>
	<label class="check">
		<input type="checkbox" data-testid="closed-choice" bind:checked={closed} />
		{m.start.manual}
	</label>
	{#if closed}
		<p class="muted small">{m.start.manualNote}</p>
	{/if}
	{#if failed}
		<p class="notice" role="alert" data-testid="problem" data-problem="start:{failed}">
			{m.start.problems[failed]}
		</p>
	{/if}

	<form class="join-by-link" onsubmit={open}>
		<label class="visually-hidden" for="link">{m.common.invitationLink}</label>
		<input
			class="field"
			id="link"
			data-testid="paste"
			placeholder={m.start.linkPlaceholder}
			bind:value={pasted}
			autocomplete="off"
			spellcheck="false"
		/>
		<button type="submit" class="button" data-testid="open">{m.start.enter}</button>
	</form>
	<p class="muted small">{m.start.pasteNote}</p>
	{#if refused}
		<p class="notice" role="alert" data-testid="problem" data-problem="start:{refused}">
			{m.start.problems[refused]}
		</p>
	{/if}
</main>
<Appearance bind:this={appearance} />
