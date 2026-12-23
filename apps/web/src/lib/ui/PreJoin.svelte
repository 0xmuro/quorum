<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Before joining: name and how the last stay ended. -->
<script lang="ts">
	import { resolve } from '$app/paths';
	import Shield from './Shield.svelte';
	import Toggles from './Toggles.svelte';
	import { readFounderKey } from '#lib/call/founder.ts';
	import type { CallSession } from '#lib/call/session.svelte.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import { showing } from './showing.ts';
	import type { Trouble } from './texts.ts';

	interface Props {
		closed: boolean;
		hosting: boolean;
		troubles: Trouble[];
		busy: boolean;
		stream: MediaStream | null;
		micOn: boolean;
		cameraOn: boolean;
		switching: boolean;
		session: CallSession;
		settings: (section: 'sound' | 'video') => void;
		mic: (on: boolean) => void;
		camera: (on: boolean) => void;
		name: string;
		relayed: boolean;
		preview: () => void;
		join: () => void;
		/** Tries again with this founder key. */
		open: (key: string) => void;
		stop: () => void;
	}

	let {
		closed,
		hosting,
		troubles,
		busy,
		stream,
		micOn,
		cameraOn,
		switching,
		session,
		settings,
		mic,
		camera,
		name = $bindable(),
		relayed = $bindable(),
		preview,
		join,
		open,
		stop
	}: Props = $props();

	const m = $derived(locale.m);

	function submit(event: SubmitEvent) {
		event.preventDefault();
		join();
	}

	let typed = $state('');
	let malformed = $state(false);
	function openRoom(event: SubmitEvent) {
		event.preventDefault();
		const key = readFounderKey(typed);
		malformed = key === null;
		if (key === null) return;
		typed = '';
		open(key);
	}
</script>

<header class="top">
	<a class="brand" href={resolve('/')}>Quorum</a>
	<Shield />
</header>
<main class="center center--wide" id="main" tabindex="-1">
	<h1>{m.join.ready}</h1>
	{#if closed}
		<p class="muted" data-testid="closed" data-hosting={hosting}>
			{hosting ? m.join.closedHosting : m.join.closedGuest}
		</p>
	{/if}
	<div class="preview stage">
		<div class="tile">
			{#if stream}
				<video
					class="self"
					data-testid="local"
					aria-label={m.common.you}
					autoplay
					playsinline
					muted
					{@attach showing(stream)}
				></video>
				<span class="tile__name">{m.join.thisIsYou}</span>
			{:else if !cameraOn}
				<div class="tile__note">
					<p class="muted">{m.common.cameraOff}</p>
				</div>
			{:else}
				<div class="tile__note">
					<button type="button" class="button" disabled={busy} onclick={preview}>
						{m.join.showCamera}
					</button>
					<p class="muted small">{m.join.cameraNote}</p>
				</div>
			{/if}
		</div>
		<div class="preview__controls">
			<Toggles
				{micOn}
				{cameraOn}
				busy={busy || switching}
				{mic}
				{camera}
				{session}
				{settings}
			/>
		</div>
	</div>
	{#each troubles as trouble (trouble.code)}
		{@const section = trouble.section}
		<p class="notice" role="alert" data-testid="problem" data-problem={trouble.code}>
			{trouble.text}
			{#if section}
				<button
					type="button"
					class="button"
					data-testid="choose-another"
					onclick={() => settings(section)}
				>
					{m.common.chooseAnother}
				</button>
			{/if}
		</p>
	{/each}
	{#if session.view.unopened}
		<p class="notice" role="status" data-testid="unopened" data-offered={session.offered}>
			{session.offered ? m.founder.wrong : m.founder.unopened}
		</p>
		<details>
			<summary data-testid="founder-mine">{m.founder.mine}</summary>
			<form onsubmit={openRoom}>
				<label class="visually-hidden" for="founder">{m.founder.key}</label>
				<input
					class="field"
					id="founder"
					type="password"
					autocomplete="off"
					data-testid="founder-key"
					placeholder={m.founder.key}
					bind:value={typed}
				/>
				<button type="submit" class="button" data-testid="founder-open">
					{m.founder.open}
				</button>
			</form>
			{#if malformed}
				<p class="notice" role="alert">{m.founder.malformed}</p>
			{/if}
			<p class="muted small">{m.founder.note}</p>
		</details>
		<p>
			<button
				type="button"
				class="button button--text"
				data-testid="founder-stop"
				onclick={stop}
			>
				{m.founder.stop}
			</button>
		</p>
	{/if}
	<form onsubmit={submit}>
		<label class="visually-hidden" for="name">{m.join.name}</label>
		<input
			class="field"
			id="name"
			data-testid="name"
			maxlength="40"
			placeholder={m.join.name}
			bind:value={name}
		/>
		<button type="submit" class="button button--primary" data-testid="join" disabled={busy}>
			{m.join.join}
		</button>
	</form>
	<p>
		<button type="button" class="button button--text" popovertarget="invite">
			{m.join.invite}
		</button>
	</p>
	<p>
		<button
			type="button"
			class="button button--text"
			data-testid="devices-open"
			onclick={() => settings('sound')}
		>
			{m.join.devices}
		</button>
	</p>
	<p>
		<button
			type="button"
			class="button button--text"
			data-testid="settings"
			popovertarget="settings"
		>
			{m.join.options}
		</button>
	</p>
	{#if relayed}
		<p class="muted small">{m.join.relayed}</p>
	{/if}
	<div class="menu menu--middle" id="settings" popover role="dialog" aria-label={m.join.options}>
		<label class="check">
			<input type="checkbox" data-testid="relay" bind:checked={relayed} />
			{m.join.relayHide}
		</label>
	</div>
</main>
