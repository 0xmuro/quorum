<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { tick } from 'svelte';
	import { invitationTo } from '#lib/call/invitations.ts';
	import { organizerSeed } from '#lib/call/organizer.ts';
	import { keepRelayOnly, relayOnly } from '#lib/call/relaying.ts';
	import { CallSession } from '#lib/call/session.svelte.ts';
	import { loadCore } from '#lib/core/index.ts';
	import type { Invitation } from '#lib/core/pkg/quorum.js';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import Call from '#lib/ui/Call.svelte';
	import Invite from '#lib/ui/Invite.svelte';
	import PreJoin from '#lib/ui/PreJoin.svelte';
	import Settings from '#lib/ui/Settings.svelte';
	import { shortcutOf } from '#lib/ui/shortcuts.ts';
	import Waiting from '#lib/ui/Waiting.svelte';
	import {
		controlLostTrouble,
		linkTrouble,
		lostTrouble,
		stayOf,
		stayText,
		troubleOf,
		type LinkProblem
	} from '#lib/ui/texts.ts';

	/** How long a transient message stays. */
	const SAID_MS = 3000;
	const m = $derived(locale.m);

	const room = $derived(page.params.room ?? '');
	let invitation = $state.raw<Invitation | null>(null);
	let unusable = $state<LinkProblem | null>(null);
	let copied = $state(false);
	let said = $state('');
	let removed = $state(false);
	let name = $state('');
	let relayed = $state(relayOnly());
	let session = $state.raw(new CallSession());
	let settingsWindow = $state<{
		open: (section: 'sound' | 'video' | 'general') => Promise<void>;
	}>();
	let fading: ReturnType<typeof setTimeout> | undefined;

	$effect(() => {
		const id = room;
		let current = true;
		const mine = new CallSession();
		session = mine;
		// The device list is read from the start without prompting.
		void mine.scan();
		invitation = null;
		unusable = null;
		copied = false;
		said = '';
		removed = false;
		loadCore().then(
			() => {
				if (!current) return;
				// Taken from the address before the router started (hooks.client.ts).
				const reading = invitationTo(id);
				if ('problem' in reading) unusable = reading.problem;
				else invitation = reading.invitation;
			},
			() => {
				if (current) unusable = 'core';
			}
		);
		return () => {
			current = false;
			clearTimeout(fading);
			mine.dispose();
		};
	});

	const closed = $derived(invitation?.organizer() !== undefined);
	const hosting = $derived(closed && organizerSeed(room) !== null);
	const link = $derived(
		invitation
			? `${location.origin}${resolve('/r/[room]', { room })}#${invitation.fragment()}`
			: ''
	);
	const stay = $derived(stayOf(session.view));
	/** Whether the call screen is shown. */
	const inCall = $derived(stay !== 'idle' && stay !== 'joining' && stay !== 'waiting');
	const troubles = $derived.by(() => {
		const trouble = troubleOf(m, session.problem, session.view, closed, session.relayOnly);
		const found = trouble ? [trouble] : [];
		if (session.lost) found.push(lostTrouble(m, session.lost));
		return session.view.controlLost ? [...found, controlLostTrouble(m)] : found;
	});

	/** Current screen; on change the keyboard focus moves to it. */
	const screen = $derived(
		unusable
			? 'unusable'
			: !invitation
				? 'loading'
				: stay === 'waiting'
					? 'waiting'
					: inCall
						? 'call'
						: 'join'
	);
	const title = $derived(
		screen === 'unusable'
			? m.titles.unusable
			: screen === 'waiting'
				? m.titles.waiting
				: screen === 'call'
					? m.titles.call
					: screen === 'join'
						? m.titles.join
						: m.titles.start
	);
	let shownBefore = '';
	$effect(() => {
		const now = screen;
		if (shownBefore !== '' && shownBefore !== 'loading' && now !== shownBefore) {
			void tick().then(() => document.getElementById('main')?.focus());
		}
		shownBefore = now;
	});

	function say(text: string) {
		clearTimeout(fading);
		said = text;
		fading = setTimeout(() => (said = ''), SAID_MS);
	}

	function setMic(on: boolean) {
		session.setMic(on);
		if (!on) say(m.call.muted);
		else if (said === m.call.muted) said = '';
	}

	const setCamera = (on: boolean) => void session.setCamera(on);

	/** Microphone and camera shortcuts with the system modifier. */
	function press(event: KeyboardEvent) {
		const action = shortcutOf(event);
		// Only before joining and in a call, and not under a dialog.
		if (!action || !invitation || stay === 'waiting' || document.querySelector('dialog[open]'))
			return;
		event.preventDefault();
		if (action === 'microphone') setMic(!session.micOn);
		else if (!session.switching) setCamera(!session.cameraOn);
	}
	const openSettings = (section: 'sound' | 'video') => void settingsWindow?.open(section);

	function openInvite() {
		const invite = document.getElementById('invite');
		if (invite && !invite.matches(':popover-open')) invite.showPopover();
	}

	async function copy() {
		try {
			await navigator.clipboard.writeText(link);
		} catch {
			// Without clipboard access the link is shown for manual copying.
			openInvite();
			return;
		}
		copied = true;
		say(m.call.copied);
	}

	function join() {
		if (!invitation) return;
		keepRelayOnly(relayed);
		session.relayOnly = relayed;
		void session.join(invitation, name);
	}

	function remove() {
		removed = true;
		session.exclude();
	}
</script>

<svelte:head>
	<title>{title}</title>
</svelte:head>

<svelte:window onkeydown={press} />

{#if unusable}
	<header class="top"><a class="brand" href={resolve('/')}>Quorum</a></header>
	<main class="center" id="main" tabindex="-1">
		<h1>{m.unusable.heading}</h1>
		<p class="notice" role="alert" data-testid="problem" data-problem="link:{unusable}">
			{linkTrouble(m, unusable).text}
		</p>
		<a class="button" href={resolve('/')}>{m.unusable.home}</a>
	</main>
{:else if invitation}
	<p class="visually-hidden" role="status" data-testid="status" data-state={stay}>
		{stayText(m, stay, closed)}
	</p>
	{#if inCall}
		<Call
			{closed}
			{stay}
			{troubles}
			{said}
			knocking={session.view.knock?.name ?? null}
			{removed}
			removable={session.view.secured !== null && (!closed || hosting)}
			local={session.local}
			remote={session.remote}
			people={session.people}
			group={session.view.relay}
			removePerson={(member: number) => session.excludeMember(member)}
			micOn={session.micOn}
			cameraOn={session.cameraOn}
			switching={session.switching}
			{session}
			settings={openSettings}
			mic={setMic}
			camera={setCamera}
			firstFrame={() => session.showedRemoteFrame()}
			answer={(letIn: boolean) => session.answerKnock(letIn)}
			{remove}
			copy={() => void copy()}
			invite={openInvite}
			leave={() => session.leave()}
		/>
	{:else if stay === 'waiting'}
		<Waiting {closed} {troubles} leave={() => session.leave()} />
	{:else}
		<PreJoin
			{closed}
			{hosting}
			{troubles}
			busy={session.busy || stay === 'joining'}
			stream={session.local}
			micOn={session.micOn}
			cameraOn={session.cameraOn}
			switching={session.switching}
			{session}
			settings={openSettings}
			mic={(on: boolean) => session.setMic(on)}
			camera={setCamera}
			bind:name
			bind:relayed
			preview={() => void session.preview()}
			{join}
			open={(key: string) => void (invitation && session.open(invitation, name, key))}
			stop={() => session.leave()}
		/>
	{/if}
	<Invite {link} {copied} onStage={inCall} copy={() => void copy()} />
	<Settings bind:this={settingsWindow} {session} {inCall} />
	<!-- Call statistics for browser tests: counts and times only, no content. -->
	<p
		hidden
		data-testid="figures"
		data-epoch={session.view.epoch}
		data-joined={session.timing.joined}
		data-secured={session.timing.secured}
		data-connected={session.timing.connected}
		data-first-frame={session.timing.firstFrame}
		data-sealed={session.frames.sealed}
		data-opened={session.frames.opened}
		data-dropped={session.frames.dropped}
		data-waited={session.frames.waited}
	></p>
{/if}
