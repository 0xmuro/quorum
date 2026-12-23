<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- The call: a thin header, people, a thin bar. Video elements persist while the call is shown. -->
<script lang="ts">
	import Icon from './Icon.svelte';
	import People from './People.svelte';
	import Presentation from './Presentation.svelte';
	import Shield from './Shield.svelte';
	import Toggles from './Toggles.svelte';
	import type { CallSession } from '#lib/call/session.svelte.ts';
	import type { Person } from '#lib/call/people.ts';
	import { listening } from '#lib/call/sound.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import { hearing, showing } from './showing.ts';
	import { measuredTiles } from './measured.ts';
	import { elapsed, stayText, type Stay, type Trouble } from './texts.ts';

	interface Props {
		closed: boolean;
		stay: Stay;
		troubles: Trouble[];
		/** A transient message, usually empty. */
		said: string;
		/** Name the knocker gave; `null` if nobody knocks. */
		knocking: string | null;
		removed: boolean;
		removable: boolean;
		local: MediaStream | null;
		remote: MediaStream | null;
		/** Relayed call: members on the stage, and whether it is relayed. */
		people: Person<MediaStream>[];
		group: boolean;
		/** Removes a group member by server number. */
		removePerson: (member: number) => void;
		micOn: boolean;
		cameraOn: boolean;
		switching: boolean;
		session: CallSession;
		settings: (section: 'sound' | 'video') => void;
		mic: (on: boolean) => void;
		camera: (on: boolean) => void;
		firstFrame: () => void;
		answer: (letIn: boolean) => void;
		remove: () => void;
		copy: () => void;
		invite: () => void;
		leave: () => void;
	}

	let {
		closed,
		stay,
		troubles,
		said,
		knocking,
		removed,
		removable,
		local,
		remote,
		people,
		group,
		removePerson,
		micOn,
		cameraOn,
		switching,
		session,
		settings,
		mic,
		camera,
		firstFrame,
		answer,
		remove,
		copy,
		invite,
		leave
	}: Props = $props();

	const m = $derived(locale.m);
	/** Own picture hidden by a stored preference. */
	const ownHidden = $derived(!session.prefs.seeSelf);
	/** First letter of a name, for a face without picture. */
	const initial = (name: string) => [...name.trim()][0]?.toUpperCase() ?? '?';
	/** Stage columns for the number of people, self included. */
	const groupCols = $derived.by(() => {
		const count = Math.max(people.length, 1) + (ownHidden ? 0 : 1);
		return count <= 1 ? 1 : count <= 4 ? 2 : count <= 6 ? 3 : 4;
	});
	/** Stage rows, likewise. */
	const groupRows = $derived(
		Math.ceil((Math.max(people.length, 1) + (ownHidden ? 0 : 1)) / groupCols)
	);
	const began = performance.now();
	let now = $state(began);

	$effect(() => {
		const timer = setInterval(() => (now = performance.now()), 1000);
		return () => clearInterval(timer);
	});

	// Tile sizes and page visibility, so the relay sends smaller layers for small tiles and none when
	// hidden. Then the presentation: another member's or the own one.
	let pictureInPicture = $state<() => Promise<void>>();
	/** A relayed group call, with a people list and, for the organizer, talk mode. */
	const inGroup = $derived(session.view.relay && session.view.roster.length > 1);
	/** Faces hidden so the presentation fills the stage, while it lasts. */
	let pinned = $state(false);
	const canPictureInPicture = $derived(
		typeof document !== 'undefined' && Boolean(document.pictureInPictureEnabled)
	);
	const presentation = $derived(session.presentation);
	/** Stage content: another member's screen or the own document. */
	const stage = $derived.by(() => {
		if (presentation) return { ...presentation, label: m.call.shows(presentation.name) };
		const own = session.ownShow;
		if (!own) return null;
		const label =
			session.presenting === 'document' ? m.call.youShowDocument : m.call.youShowScreen;
		return { stream: own, paused: false, label };
	});
	const someoneShows = $derived(session.presenterName);
	let documentInput: HTMLInputElement | undefined = $state();
	const pickDocument = () => documentInput?.click();
	const documentChosen = (event: Event) => {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (file) void session.presentDocument(file);
	};
	const shareProblem = $derived.by(() => {
		const refused = session.shareRefused;
		if (refused === 'busy') return m.call.someoneShows(someoneShows ?? '');
		if (refused === 'not_organizer') return m.call.onlyOrganizerShows;
		if (refused !== null) return m.call.shareFailed;
		if (session.captureFailed !== null) return m.call.captureFailed(session.captureFailed);
		const failed = session.documentFailed;
		return failed === null ? '' : m.call.documentFailed[failed];
	});
	// Arrow and page keys turn document pages.
	$effect(() => {
		if (session.presenting !== 'document') return;
		const turn = (event: KeyboardEvent) => {
			const target = event.target as HTMLElement | null;
			if (target?.closest('input, textarea, select, [contenteditable]')) return;
			const forward = event.key === 'ArrowRight' || event.key === 'PageDown';
			const back = event.key === 'ArrowLeft' || event.key === 'PageUp';
			if (!forward && !back) return;
			event.preventDefault();
			void session.turnPage(forward ? 1 : -1);
		};
		document.addEventListener('keydown', turn);
		return () => document.removeEventListener('keydown', turn);
	});

	const measured = measuredTiles(() => session.wants);
	$effect(() => {
		const seen = () => session.wants.hide(document.visibilityState === 'hidden');
		seen();
		document.addEventListener('visibilitychange', seen);
		return () => document.removeEventListener('visibilitychange', seen);
	});
</script>

<div class="call stage">
	<header class="top">
		<div class="where">
			<Shield />
			<span>{closed ? m.call.closedMeeting : m.call.meeting}, {elapsed(now - began)}</span>
		</div>
		{#if said}
			<p class="said" role="status">{said}</p>
		{/if}
		{#if knocking !== null}
			<div class="ask" role="alert" data-testid="knock">
				<span class="ask__who">
					<span><bdi>{knocking || m.call.knock.nobody}</bdi> {m.call.knock.wants}</span>
					<small>{m.call.knock.unverified}</small>
				</span>
				<span class="ask__answers">
					<button
						type="button"
						class="button button--primary"
						data-testid="let-in"
						onclick={() => answer(true)}
					>
						{m.call.knock.letIn}
					</button>
					<button
						type="button"
						class="button"
						data-testid="decline"
						onclick={() => answer(false)}
					>
						{m.call.knock.no}
					</button>
				</span>
			</div>
		{/if}
	</header>
	{#if troubles.length > 0}
		<div class="notices">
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
		</div>
	{/if}
	{#if inGroup && session.talk !== null}
		<div class="notices">
			<p class="notice" role="status" data-testid="talk-notice">
				{session.listening ? m.call.talkListening : m.call.talkStarted}
			</p>
		</div>
	{/if}
	{#if session.presenting || shareProblem}
		<div class="notices">
			{#if session.presenting}
				<div class="presenting" role="status" data-testid="presenting">
					<span>
						{session.presenting === 'document'
							? m.call.youShowDocument
							: m.call.youShowScreen}
					</span>
					{#if session.presenting === 'screen'}
						<button
							type="button"
							class="button"
							data-testid="preview-own"
							aria-pressed={session.previewing}
							onclick={() => (session.previewing = !session.previewing)}
						>
							{m.call.previewOwn}
						</button>
					{/if}
					{#if session.documentPage}
						{@const shown = session.documentPage}
						<span class="presenting__pages">
							<button
								type="button"
								class="icon"
								data-testid="page-previous"
								aria-label={m.call.previousPage}
								title={m.call.previousPage}
								disabled={shown.page <= 1}
								onclick={() => void session.turnPage(-1)}
							>
								<Icon name="caret-left" />
							</button>
							<span data-testid="page">{m.call.page(shown.page, shown.pages)}</span>
							<button
								type="button"
								class="icon"
								data-testid="page-next"
								aria-label={m.call.nextPage}
								title={m.call.nextPage}
								disabled={shown.page >= shown.pages}
								onclick={() => void session.turnPage(1)}
							>
								<Icon name="caret-right" />
							</button>
						</span>
					{/if}
					<button
						type="button"
						class="button"
						data-testid="share-stop"
						onclick={() => void session.stopPresenting()}
					>
						{m.call.stopSharing}
					</button>
				</div>
			{/if}
			{#if shareProblem}
				<p class="notice" role="alert" data-testid="share-refused">{shareProblem}</p>
			{/if}
		</div>
	{/if}
	{#if session.cameraOn && session.cameraSeen !== 'seen'}
		<p class="notice" role="status" data-testid="camera-seen" data-state={session.cameraSeen}>
			{session.cameraSeen === 'waiting' ? m.call.cameraStarting : m.call.cameraUnseen}
		</p>
	{/if}
	<main
		class="room"
		class:room--presenting={stage !== null}
		class:room--pinned={pinned && stage !== null}
		id="main"
		tabindex="-1"
	>
		<h1 class="visually-hidden">{closed ? m.call.closedMeeting : m.call.meeting}</h1>
		{#if stage}
			<Presentation
				bind:pip={pictureInPicture}
				stream={stage.stream}
				label={stage.label}
				paused={stage.paused}
			/>
		{/if}
		<div
			class="people"
			class:people--group={group}
			style:--group-cols={groupCols}
			style:--group-rows={groupRows}
		>
			{#if group}
				{#each people as person (person.sender)}
					<div
						class="tile"
						data-testid="person"
						data-sender={person.sender}
						{@attach measured(person.sender)}
					>
						<video
							data-testid="remote"
							aria-label={person.name || m.call.participant}
							autoplay
							playsinline
							muted
							hidden={!person.picture}
							{@attach showing(person.stream, firstFrame)}
						></video>
						<audio
							data-testid="sound"
							autoplay
							{@attach hearing(person.stream)}
							{@attach listening(session.prefs.volume, session.prefs.speaker)}
						></audio>
						{#if !person.picture}
							<span class="tile__face" aria-hidden="true">
								{initial(person.name)}
							</span>
						{/if}
						<span class="tile__name">
							<bdi>{person.name || m.call.participant}</bdi>
						</span>
						{#if person.paused}
							<span class="tile__state" data-testid="paused">{m.call.paused}</span>
						{/if}
						{#if session.view.hands.includes(person.sender)}
							<span
								class="tile__hand"
								data-testid="hand-up"
								title={m.call.raisedHands}
							>
								<Icon name="hand" />
							</span>
						{/if}
						{#if removable && person.member !== null}
							<button
								type="button"
								class="icon tile__remove"
								data-testid="remove-person"
								aria-label={`${m.call.remove}: ${person.name || m.call.participant}`}
								title={m.call.remove}
								onclick={() =>
									person.member !== null && removePerson(person.member)}
							>
								<Icon name="user-minus" />
							</button>
						{/if}
					</div>
				{:else}
					<div class="tile">
						<div class="tile__note">
							<p>{stayText(m, stay, closed)}</p>
							{#if stay === 'alone'}
								<button type="button" class="button button--primary" onclick={copy}>
									{m.call.copyLink}
								</button>
							{/if}
						</div>
					</div>
				{/each}
			{:else}
				<div class="tile">
					<video
						data-testid="remote"
						aria-label={m.call.participant}
						autoplay
						playsinline
						muted
						hidden={!remote}
						{@attach showing(remote, firstFrame)}
					></video>
					<audio
						data-testid="sound"
						autoplay
						{@attach hearing(remote)}
						{@attach listening(session.prefs.volume, session.prefs.speaker)}
					></audio>
					{#if remote}
						<span class="tile__name">{m.call.participant}</span>
					{:else}
						<div class="tile__note">
							<p>{stayText(m, stay, closed)}</p>
							{#if stay === 'alone'}
								{#if removed}
									<p class="muted small" role="status" data-testid="removed">
										{closed ? m.call.removedClosed : m.call.removedOpen}
									</p>
								{/if}
								<button type="button" class="button button--primary" onclick={copy}>
									{m.call.copyLink}
								</button>
							{/if}
						</div>
					{/if}
				</div>
			{/if}
			<div class="tile" data-self hidden={ownHidden}>
				<video
					class="self"
					data-testid="local"
					aria-label={m.common.you}
					autoplay
					playsinline
					muted
					hidden={!local}
					{@attach showing(local)}
				></video>
				{#if !local}
					<div class="tile__note">
						<p class="muted">{m.common.cameraOff}</p>
					</div>
				{/if}
				<span class="tile__name">{m.common.you}</span>
			</div>
		</div>
	</main>
	<div class="bar" role="group" aria-label={m.call.controls}>
		<Toggles {micOn} {cameraOn} busy={switching} {mic} {camera} {session} {settings} />
		{#if inGroup}
			<button
				type="button"
				class="icon"
				data-testid="people-open"
				popovertarget="people"
				aria-label={m.call.people}
				title={m.call.people}
			>
				<Icon name="users" />
				<span class="count">{session.view.roster.length}</span>
			</button>
			<People {session} />
			{#if session.listening}
				<button
					type="button"
					class="icon icon--toggle"
					data-testid="hand"
					aria-pressed={session.handUp}
					aria-label={session.handUp ? m.call.handDown : m.call.hand}
					title={session.handUp ? m.call.handDown : m.call.hand}
					onclick={() => session.raiseHand(!session.handUp)}
				>
					<Icon name="hand" />
				</button>
			{/if}
		{/if}
		{#if session.presenting}
			<button
				type="button"
				class="icon"
				data-testid="share-stop-icon"
				aria-label={m.call.stopSharing}
				title={m.call.stopSharing}
				onclick={() => void session.stopPresenting()}
			>
				<Icon name="stop-circle" />
			</button>
		{:else}
			<button
				type="button"
				class="icon"
				data-testid="share"
				popovertarget="share"
				aria-label={m.call.share}
				title={someoneShows === null ? m.call.share : m.call.someoneShows(someoneShows)}
				disabled={someoneShows !== null}
			>
				<Icon name="monitor-arrow-up" />
			</button>
			<div class="menu" id="share" popover role="dialog" aria-label={m.call.share}>
				<ul class="menu__items">
					<li>
						<button
							type="button"
							data-testid="share-screen"
							popovertarget="share"
							popovertargetaction="hide"
							onclick={() => void session.presentScreen()}
						>
							<Icon name="monitor-arrow-up" />{m.call.shareScreen}
						</button>
					</li>
					<li>
						<button
							type="button"
							data-testid="share-document"
							popovertarget="share"
							popovertargetaction="hide"
							onclick={pickDocument}
						>
							<Icon name="file-pdf" />{m.call.shareDocument}
						</button>
					</li>
				</ul>
			</div>
		{/if}
		<input
			type="file"
			accept="application/pdf,.pdf"
			hidden
			data-testid="document-file"
			bind:this={documentInput}
			onchange={documentChosen}
		/>
		<button
			type="button"
			class="icon"
			data-testid="more"
			popovertarget="more"
			aria-label={m.call.more}
			title={m.call.more}
		>
			<Icon name="dots-three" />
		</button>
		<div class="menu" id="more" popover role="dialog" aria-label={m.call.more}>
			<ul class="menu__items">
				<li>
					<!-- Opened by the page rather than inside this menu, which then closes. -->
					<button type="button" onclick={invite}>
						<Icon name="link-simple" />{m.call.invite}
					</button>
				</li>
				<li>
					<button
						type="button"
						data-testid="settings-open"
						popovertarget="more"
						popovertargetaction="hide"
						onclick={() => settings('sound')}
					>
						<Icon name="gear-six" />{m.call.settings}
					</button>
				</li>
				{#if stage}
					<li>
						<button
							type="button"
							data-testid="pin-show"
							aria-pressed={pinned}
							popovertarget="more"
							popovertargetaction="hide"
							onclick={() => (pinned = !pinned)}
						>
							<Icon name="push-pin" />{pinned ? m.call.unpinShow : m.call.pinShow}
						</button>
					</li>
					{#if canPictureInPicture}
						<li>
							<button
								type="button"
								data-testid="picture-in-picture"
								popovertarget="more"
								popovertargetaction="hide"
								onclick={() => void pictureInPicture?.()}
							>
								<Icon name="picture-in-picture" />{m.call.pictureInPicture}
							</button>
						</li>
					{/if}
				{/if}
				{#if inGroup && session.organizing}
					<li>
						<button
							type="button"
							data-testid="talk-toggle"
							popovertarget="more"
							popovertargetaction="hide"
							onclick={() => session.setTalk(session.talk === null)}
						>
							<Icon name="hand" />{session.talk === null
								? m.call.startTalk
								: m.call.endTalk}
						</button>
					</li>
				{/if}
				<li class="only-phone">
					<button
						type="button"
						data-testid="flip-camera"
						popovertarget="more"
						popovertargetaction="hide"
						onclick={() => void session.turnToNextCamera()}
					>
						<Icon name="camera-rotate" />{m.call.flipCamera}
					</button>
				</li>
				<li>
					<button
						type="button"
						popovertarget="more"
						popovertargetaction="hide"
						onclick={() => session.setSeeSelf(ownHidden)}
					>
						<Icon name="eye-slash" />{ownHidden ? m.call.showSelf : m.call.hideSelf}
					</button>
				</li>
				{#if removable}
					<li class="apart">
						<button
							type="button"
							data-testid="remove"
							popovertarget="more"
							popovertargetaction="hide"
							onclick={remove}
						>
							<Icon name="user-minus" />{m.call.remove}
						</button>
					</li>
				{/if}
			</ul>
		</div>
		<button
			type="button"
			class="icon icon--leave"
			data-testid="leave"
			aria-label={m.call.leave}
			title={m.call.leave}
			onclick={leave}
		>
			<Icon name="phone-disconnect" />
		</button>
	</div>
</div>
