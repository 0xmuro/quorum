<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Device settings in one modal dialog with sound and video sections and a group per device.
     Choices apply at once, with no save button. Level meter and tests are here so a device can
     be tried. Opened only by a press, and the browser is asked for nothing before it. -->
<script lang="ts">
	import type { CallSession } from '#lib/call/session.svelte.ts';
	import { chosenIn, deviceName } from '#lib/call/devices.ts';
	import { litBlocks } from '#lib/call/level.ts';
	import {
		playTone,
		supportsRecording,
		supportsSpeakerChoice,
		testMicrophone,
		watchLevel,
		type TestPhase
	} from '#lib/call/sound.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import General from './General.svelte';
	import Icon from './Icon.svelte';
	import Switch from './Switch.svelte';
	import { showing } from './showing.ts';
	import { accessText, testLabel } from './texts.ts';

	interface Props {
		session: CallSession;
		/** In a call, where the self view can be hidden. */
		inCall: boolean;
	}

	let { session, inCall }: Props = $props();
	const m = $derived(locale.m);

	type Section = 'sound' | 'video' | 'general';
	const sections: Section[] = ['sound', 'video', 'general'];
	const BLOCKS = 24;
	const speakerChoice = supportsSpeakerChoice();
	const recording = supportsRecording();

	let dialog = $state<HTMLDialogElement>();
	let section = $state<Section>('sound');
	let shown = $state(false);
	let level = $state(0);
	let testing = $state<TestPhase | null>(null);
	let testFailed = $state(false);
	let playing = $state(false);
	let stopTest: AbortController | null = null;
	/** Focus to restore on close. */
	let returnTo: HTMLElement | null = null;

	const lists = $derived(session.devices);
	const prefs = $derived(session.prefs);
	/** Device names appear only after access is allowed. */
	const named = $derived(lists.named);
	const lit = $derived(litBlocks(level, BLOCKS));
	const microphoneChosen = $derived(chosenIn(lists.microphones, prefs.microphone));
	const speakerChosen = $derived(chosenIn(lists.speakers, prefs.speaker));
	const cameraChosen = $derived(chosenIn(lists.cameras, prefs.camera));
	const denied = $derived(session.problem === 'devices');

	/** Opens a section after the device list arrived, so no notice appears later. */
	export async function open(wanted: Section = 'sound') {
		returnTo = whereFocusWas();
		section = wanted;
		if (session.scanned) void session.scan();
		else await session.scan();
		if (!dialog || dialog.open) return;
		dialog.showModal();
		shown = true;
		// Focus starts on the open section, not the close button.
		dialog.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
	}

	/**
	 * Focus was on a key or menu item; a menu item vanishes with its menu, so its opener stands
	 * in.
	 */
	function whereFocusWas(): HTMLElement | null {
		const now = document.activeElement;
		if (!(now instanceof HTMLElement)) return null;
		const menu = now.closest<HTMLElement>('[popover]');
		if (!menu) return now;
		return document.querySelector<HTMLElement>(`[popovertarget="${menu.id}"]`);
	}

	function closed() {
		shown = false;
		stopTest?.abort();
		returnTo?.focus();
	}

	/** A press on the backdrop closes, like Escape. */
	function outside(event: MouseEvent & { currentTarget: EventTarget & HTMLDialogElement }) {
		// Keyboard presses on inner keys also report clicks at (0, 0), so only clicks on the dialog
		// itself count as outside.
		if (event.target !== event.currentTarget) return;
		const box = event.currentTarget.getBoundingClientRect();
		const inside =
			event.clientX >= box.left &&
			event.clientX <= box.right &&
			event.clientY >= box.top &&
			event.clientY <= box.bottom;
		if (!inside) event.currentTarget.close();
	}

	/** Arrows cycle sections; Home and End go to the ends. */
	function keys(event: KeyboardEvent) {
		const at = sections.indexOf(section);
		const next =
			event.key === 'Home'
				? 0
				: event.key === 'End'
					? sections.length - 1
					: ['ArrowDown', 'ArrowRight'].includes(event.key)
						? (at + 1) % sections.length
						: ['ArrowUp', 'ArrowLeft'].includes(event.key)
							? (at + sections.length - 1) % sections.length
							: -1;
		if (next < 0) return;
		event.preventDefault();
		section = sections[next];
		dialog?.querySelector<HTMLElement>(`#tab-${section}`)?.focus();
	}

	// Level of the sent microphone while the sound section is shown.
	$effect(() => {
		const track = session.microphone;
		if (!shown || section !== 'sound' || !track) {
			level = 0;
			return;
		}
		const stop = watchLevel(track, (value) => (level = value));
		return () => {
			stop();
			level = 0;
		};
	});

	async function tone() {
		if (playing) return;
		playing = true;
		try {
			await playTone(prefs.speaker, prefs.volume);
		} catch {
			// A browser that cannot make the sound shows nothing.
		} finally {
			playing = false;
		}
	}

	async function record() {
		const track = session.microphone;
		if (!track || testing) return;
		stopTest = new AbortController();
		testFailed = false;
		try {
			await testMicrophone(
				track,
				prefs.speaker,
				prefs.volume,
				(phase) => (testing = phase),
				stopTest.signal
			);
		} catch {
			testFailed = true;
		} finally {
			testing = null;
			stopTest = null;
		}
	}

	const pick = (event: Event & { currentTarget: HTMLSelectElement }) => event.currentTarget.value;
</script>

<dialog
	class={['sheet', inCall && 'stage']}
	id="devices"
	data-testid="settings-window"
	aria-labelledby="devices-title"
	bind:this={dialog}
	onclose={closed}
	onclick={outside}
>
	<div class="sheet__head">
		<h2 id="devices-title">{m.settings.title}</h2>
		<button
			type="button"
			class="icon icon--plain"
			data-testid="settings-close"
			aria-label={m.common.close}
			title={m.common.close}
			onclick={() => dialog?.close()}
		>
			<Icon name="x" />
		</button>
	</div>
	{#if session.scanned && !named}
		<div class="sheet__alert" data-testid="settings-access">
			<p class="notice"><span>{accessText(m, denied)}</span></p>
			<button
				type="button"
				class="button"
				data-testid="settings-allow"
				disabled={session.busy}
				onclick={() => void session.preview()}
			>
				{denied ? m.settings.again : m.settings.allow}
			</button>
		</div>
	{/if}
	<div class="sheet__layout">
		<div class="tabs" role="tablist" aria-label={m.settings.sections}>
			<button
				type="button"
				role="tab"
				class="tab"
				id="tab-sound"
				data-testid="tab-sound"
				aria-controls="panel-sound"
				aria-selected={section === 'sound'}
				tabindex={section === 'sound' ? 0 : -1}
				onclick={() => (section = 'sound')}
				onkeydown={keys}
			>
				<Icon name="speaker-high" /><span>{m.settings.tabs.sound}</span>
			</button>
			<button
				type="button"
				role="tab"
				class="tab"
				id="tab-video"
				data-testid="tab-video"
				aria-controls="panel-video"
				aria-selected={section === 'video'}
				tabindex={section === 'video' ? 0 : -1}
				onclick={() => (section = 'video')}
				onkeydown={keys}
			>
				<Icon name="video-camera" /><span>{m.settings.tabs.video}</span>
			</button>
			<button
				type="button"
				role="tab"
				class="tab"
				id="tab-general"
				data-testid="tab-general"
				aria-controls="panel-general"
				aria-selected={section === 'general'}
				tabindex={section === 'general' ? 0 : -1}
				onclick={() => (section = 'general')}
				onkeydown={keys}
			>
				<Icon name="globe" /><span>{m.settings.tabs.general}</span>
			</button>
		</div>
		<div
			role="tabpanel"
			class="tabpanel"
			id="panel-sound"
			aria-labelledby="tab-sound"
			hidden={section !== 'sound'}
		>
			<section class="sheet__group" aria-labelledby="mic-title">
				<h3 id="mic-title">{m.settings.microphone}</h3>
				<span class="select">
					<select
						id="mic-select"
						data-testid="mic-select"
						aria-labelledby="mic-title"
						disabled={!named}
						onchange={(event) => void session.chooseMicrophone(pick(event))}
					>
						{#each lists.microphones as device (device.id)}
							<option value={device.id} selected={device.id === microphoneChosen}>
								{deviceName(device, 'microphone', m.devices)}
							</option>
						{:else}
							<option value="">
								{named ? m.settings.noMicrophone : m.settings.noAccess}
							</option>
						{/each}
					</select>
					<Icon name="caret-down" />
				</span>
				<div class="meter">
					<div
						class="meter__bar"
						role="meter"
						data-testid="level"
						aria-label={m.settings.level}
						aria-valuemin="0"
						aria-valuemax="100"
						aria-valuenow={Math.round(level * 100)}
					>
						{#each { length: BLOCKS }, index (index)}
							<i class:on={index < lit}></i>
						{/each}
					</div>
					{#if !named}
						<p class="meter__hint muted small">
							{m.settings.levelNoAccess}
						</p>
					{:else if !session.micOn}
						<p class="meter__hint muted small" data-testid="level-muted">
							{m.settings.levelMuted}
						</p>
					{:else}
						<p class="meter__hint muted small">{m.settings.levelLive}</p>
					{/if}
				</div>
				<button
					type="button"
					class="button"
					data-testid="record-test"
					data-state={testing ?? 'idle'}
					disabled={!recording || !named || !session.micOn || !session.microphone}
					aria-busy={testing !== null}
					onclick={() => void record()}
				>
					{testLabel(m, testing)}
				</button>
				<p class="muted small" role="status">
					{#if !recording}
						{m.settings.noRecorder}
					{:else if testFailed}
						{m.settings.recordFailed}
					{:else}
						{m.settings.recordNote}
					{/if}
				</p>
				<Switch
					label={m.settings.offOnJoin}
					checked={prefs.joinMicOff}
					change={(on: boolean) => session.setJoinOff('microphone', on)}
					testid="join-mic-off"
				/>
			</section>
			<section class="sheet__group" aria-labelledby="output-title">
				<h3 id="output-title">{m.settings.speaker}</h3>
				{#if speakerChoice}
					<span class="select">
						<select
							id="output-select"
							data-testid="output-select"
							aria-labelledby="output-title"
							disabled={!named}
							onchange={(event) => session.chooseSpeaker(pick(event))}
						>
							{#each lists.speakers as device (device.id)}
								<option value={device.id} selected={device.id === speakerChosen}>
									{deviceName(device, 'speaker', m.devices)}
								</option>
							{:else}
								<option value="">
									{named ? m.settings.noSpeaker : m.settings.noAccess}
								</option>
							{/each}
						</select>
						<Icon name="caret-down" />
					</span>
				{:else}
					<div class="setting">
						<p class="muted small" data-testid="no-speaker-choice">
							{m.settings.speakerElsewhere}
						</p>
					</div>
				{/if}
				<div class="setting">
					<label for="volume">{m.settings.volume}</label>
					<div class="range">
						<input
							type="range"
							id="volume"
							data-testid="volume"
							min="0"
							max="100"
							value={prefs.volume}
							aria-describedby="volume-value"
							oninput={(event) =>
								session.setVolume(event.currentTarget.valueAsNumber)}
						/>
						<output id="volume-value" for="volume">{prefs.volume} %</output>
					</div>
				</div>
				<button
					type="button"
					class="button"
					data-testid="tone-test"
					aria-busy={playing}
					onclick={() => void tone()}
				>
					{playing ? m.settings.testing : m.settings.test}
				</button>
			</section>
			<section class="sheet__group sheet__group--wide" aria-labelledby="processing-title">
				<h3 id="processing-title">{m.settings.processing}</h3>
				<Switch
					label={m.settings.noise}
					hint={m.settings.noiseHint}
					checked={prefs.noise}
					change={(on: boolean) => void session.setProcessing('noise', on)}
					testid="noise"
				/>
				<Switch
					label={m.settings.echo}
					hint={m.settings.echoHint}
					checked={prefs.echo}
					change={(on: boolean) => void session.setProcessing('echo', on)}
					testid="echo"
				/>
				<Switch
					label={m.settings.gain}
					hint={m.settings.gainHint}
					checked={prefs.gain}
					change={(on: boolean) => void session.setProcessing('gain', on)}
					testid="gain"
				/>
			</section>
		</div>
		<div
			role="tabpanel"
			class="tabpanel"
			id="panel-video"
			aria-labelledby="tab-video"
			hidden={section !== 'video'}
		>
			<section class="sheet__group" aria-labelledby="camera-title">
				<h3 id="camera-title">{m.settings.camera}</h3>
				<div class="sheet__preview stage">
					<div class="tile">
						{#if session.local}
							<video
								class="self"
								data-testid="settings-preview"
								aria-label={m.common.you}
								autoplay
								playsinline
								muted
								{@attach showing(session.local)}
							></video>
						{/if}
					</div>
					{#if !session.local}
						<span class="sheet__off" data-shown>
							{session.cameraOn ? m.settings.cameraNotOn : m.common.cameraOff}
						</span>
					{/if}
				</div>
				<span class="select">
					<select
						id="camera-select"
						data-testid="camera-select"
						aria-labelledby="camera-title"
						disabled={!named}
						onchange={(event) => void session.chooseCamera(pick(event))}
					>
						{#each lists.cameras as device (device.id)}
							<option value={device.id} selected={device.id === cameraChosen}>
								{deviceName(device, 'camera', m.devices)}
							</option>
						{:else}
							<option value="">
								{named ? m.settings.noCamera : m.settings.noAccess}
							</option>
						{/each}
					</select>
					<Icon name="caret-down" />
				</span>
				<p class="devices__note devices__note--off muted small">
					{m.settings.choiceKept}
				</p>
				{#if inCall}
					<Switch
						label={m.settings.seeSelf}
						checked={prefs.seeSelf}
						change={(on: boolean) => session.setSeeSelf(on)}
						testid="see-self"
					/>
				{/if}
				<Switch
					label={m.settings.offOnJoin}
					checked={prefs.joinCameraOff}
					change={(on: boolean) => session.setJoinOff('camera', on)}
					testid="join-camera-off"
				/>
			</section>
		</div>
		<div
			role="tabpanel"
			class="tabpanel"
			id="panel-general"
			aria-labelledby="tab-general"
			hidden={section !== 'general'}
		>
			<General />
		</div>
	</div>
</dialog>
