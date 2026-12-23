<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Group members and, in talk mode, who speaks, asks and listens. Only the organizer gives the
     floor. -->
<script lang="ts">
	import type { CallSession } from '#lib/call/session.svelte.ts';
	import type { Seat } from '#lib/room/messages.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';

	let { session }: { session: CallSession } = $props();
	const m = $derived(locale.m);

	const roster = $derived(session.view.roster);
	const talk = $derived(session.talk);
	const hands = $derived(session.view.hands);
	const speaking = $derived(
		talk === null ? [] : roster.filter((seat) => talk.includes(seat.leaf))
	);
	const asking = $derived(
		talk === null
			? []
			: roster.filter((seat) => hands.includes(seat.leaf) && !talk.includes(seat.leaf))
	);
	const rest = $derived(
		talk === null
			? roster
			: roster.filter((seat) => !talk.includes(seat.leaf) && !hands.includes(seat.leaf))
	);
	const label = (seat: Seat) => (seat.own ? m.common.you : seat.name);
</script>

{#snippet row(seat: Seat, action: 'give' | 'take' | null)}
	<li class="person" data-testid="person-row" data-leaf={seat.leaf}>
		<span class="person__name"><bdi>{label(seat)}</bdi></span>
		{#if action && session.organizing && !seat.own}
			<button
				type="button"
				class="button"
				data-testid={action === 'give' ? 'give-word' : 'take-word'}
				onclick={() => session.giveWord(seat.leaf, action === 'give')}
			>
				{action === 'give' ? m.call.giveWord : m.call.takeWord}
			</button>
		{/if}
	</li>
{/snippet}

<div class="menu menu--people" id="people" popover role="dialog" aria-label={m.call.people}>
	<h2 class="people__head">{m.call.people}, {roster.length}</h2>
	{#if talk !== null}
		{#if asking.length > 0}
			<h3>{m.call.raisedHands}</h3>
			<ul class="people__list" data-testid="asking">
				{#each asking as seat (seat.leaf)}{@render row(seat, 'give')}{/each}
			</ul>
		{/if}
		<h3>{m.call.speaking}</h3>
		<ul class="people__list" data-testid="speaking">
			{#each speaking as seat (seat.leaf)}{@render row(seat, 'take')}{/each}
		</ul>
		<h3>{m.call.listening}</h3>
		<ul class="people__list" data-testid="listening">
			{#each rest as seat (seat.leaf)}{@render row(seat, 'give')}{/each}
		</ul>
	{:else}
		<ul class="people__list" data-testid="everybody">
			{#each roster as seat (seat.leaf)}{@render row(seat, null)}{/each}
		</ul>
	{/if}
</div>
