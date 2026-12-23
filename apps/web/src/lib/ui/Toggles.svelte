<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- Microphone and camera toggles, before joining and in a call. Names are fixed; state is
     `aria-pressed`, icon and colour. Shortcuts are hinted and in `aria-keyshortcuts`. On wide
     screens an arrow lists devices. -->
<script lang="ts">
	import type { CallSession } from '#lib/call/session.svelte.ts';
	import { chosenIn } from '#lib/call/devices.ts';
	import { supportsSpeakerChoice } from '#lib/call/sound.ts';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import DeviceList from './DeviceList.svelte';
	import Icon from './Icon.svelte';
	import { ariaKeys, keysLabel, usesCommand } from './shortcuts.ts';

	interface Props {
		micOn: boolean;
		cameraOn: boolean;
		/** While the camera is being requested or released. */
		busy: boolean;
		mic: (on: boolean) => void;
		camera: (on: boolean) => void;
		session: CallSession;
		settings: (section: 'sound' | 'video') => void;
	}

	let { micOn, cameraOn, busy, mic, camera, session, settings }: Props = $props();

	const m = $derived(locale.m);
	const speakerChoice = supportsSpeakerChoice();
	const command = usesCommand(navigator.platform, navigator.userAgent);
	const lists = $derived(session.devices);
	const prefs = $derived(session.prefs);
	const speakers = $derived(speakerChoice ? lists.speakers : []);
</script>

<span class="split">
	<button
		type="button"
		class="icon icon--toggle"
		data-testid="mic"
		data-toggle="microphone"
		aria-label={m.toggles.microphone}
		title={session.listening
			? m.call.micShut
			: m.toggles.withKeys(m.toggles.microphone, keysLabel('microphone', command))}
		aria-keyshortcuts={ariaKeys('microphone')}
		aria-pressed={micOn && !session.listening}
		disabled={session.listening}
		onclick={() => mic(!micOn)}
	>
		<Icon name={micOn ? 'microphone' : 'microphone-slash'} />
	</button>
	<button
		type="button"
		class="icon only-wide"
		data-testid="mic-devices-open"
		aria-label={m.toggles.chooseMicrophone}
		title={m.toggles.chooseMicrophone}
		popovertarget="mic-devices"
		onclick={() => void session.scan()}
	>
		<Icon name="caret-up" />
	</button>
</span>
<DeviceList
	id="mic-devices"
	label={m.toggles.microphoneAndSpeaker}
	section="sound"
	{settings}
	groups={[
		{
			legend: m.toggles.microphone,
			name: 'microphone',
			kind: 'microphone',
			devices: lists.microphones,
			chosen: chosenIn(lists.microphones, prefs.microphone),
			choose: (id: string) => void session.chooseMicrophone(id)
		},
		...(speakers.length > 0
			? [
					{
						legend: m.toggles.speaker,
						name: 'speaker',
						kind: 'speaker' as const,
						devices: speakers,
						chosen: chosenIn(speakers, prefs.speaker),
						choose: (id: string) => session.chooseSpeaker(id)
					}
				]
			: [])
	]}
	notes={speakerChoice ? [] : [m.toggles.speakerInSystem]}
/>
<span class="split">
	<button
		type="button"
		class="icon icon--toggle"
		data-testid="camera"
		data-toggle="camera"
		aria-label={m.toggles.camera}
		title={m.toggles.withKeys(m.toggles.camera, keysLabel('camera', command))}
		aria-keyshortcuts={ariaKeys('camera')}
		aria-pressed={cameraOn}
		disabled={busy}
		onclick={() => camera(!cameraOn)}
	>
		<Icon name={cameraOn ? 'video-camera' : 'video-camera-slash'} />
	</button>
	<button
		type="button"
		class="icon only-wide"
		data-testid="camera-devices-open"
		aria-label={m.toggles.chooseCamera}
		title={m.toggles.chooseCamera}
		popovertarget="camera-devices"
		onclick={() => void session.scan()}
	>
		<Icon name="caret-up" />
	</button>
</span>
<DeviceList
	id="camera-devices"
	label={m.toggles.camera}
	section="video"
	{settings}
	groups={[
		{
			legend: m.toggles.camera,
			name: 'camera',
			kind: 'camera',
			devices: lists.cameras,
			chosen: chosenIn(lists.cameras, prefs.camera),
			choose: (id: string) => void session.chooseCamera(id)
		}
	]}
	whileOff={m.toggles.cameraWhileOff}
/>
