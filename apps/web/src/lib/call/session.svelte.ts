// SPDX-License-Identifier: AGPL-3.0-only

// One stay in one room, as the page shows it.

import { founderKey, keepFounderKey } from './founder.ts';
import type { DocumentError, ShownDocument } from './document.ts';
import {
	captureFailure,
	presentationOf,
	SCREEN_CAPTURE,
	type Shown,
	showsNoMirror
} from './share.ts';
import type { PresentAnswer } from './messages.ts';
import { loadCore } from '#lib/core/index.ts';
import { CallPhase, PeerStatus, type Invitation } from '#lib/core/pkg/quorum.js';
import type { FrameCounts, FromWorker, RoomInput, ToWorker } from '#lib/room/messages.ts';
import { spawnRoomWorker } from '#lib/room/spawn.ts';
import { CallHost, idleView, type CallView, type Clock, type Control, type Rooms } from './host.ts';
import { blankPicture, type Blank } from './blank.ts';
import { pictureState, SEEN_GRACE_MS, SEEN_LIMIT_MS } from './encoded.ts';
import { organizerSeed, signAsOrganizer } from './organizer.ts';
import { seedFor } from './returning.ts';
import { phoenixControl } from './phoenix.ts';
import { browserPeers, supportsFrameTransforms } from './rtc.ts';
import { People, type Person } from './people.ts';
import { CAMERA, Wants } from './view.ts';
import type { Tile } from './slots.ts';
import {
	isListed,
	listDevices,
	nextCamera,
	noDevices,
	SYSTEM,
	type DeviceLists
} from './devices.ts';
import { clampVolume, keepPreferences, loadPreferences, type Preferences } from './preferences.ts';

export type Problem =
	'unsupported' | 'core' | 'devices' | 'camera-missing' | 'microphone-missing' | 'key';

/** A device that went away while it was in use. */
export interface Lost {
	kind: 'microphone' | 'camera';
	name: string;
}

/** Milliseconds from pressing join to each step. */
export interface Timing {
	joined?: number;
	secured?: number;
	connected?: number;
	firstFrame?: number;
}

const clock: Clock = {
	now: () => performance.now(),
	after(ms, run) {
		const timer = setTimeout(run, ms);
		return () => clearTimeout(timer);
	}
};

const noFrames: FrameCounts = { sealed: 0, opened: 0, dropped: 0, waited: 0 };

/** In a build for development only: `?rekey=<ms>` renews the keys that often, for tests. */
function developmentRekey(): number | undefined {
	if (!import.meta.env.DEV) return undefined;
	const asked = Number(new URLSearchParams(location.search).get('rekey'));
	return Number.isFinite(asked) && asked > 0 ? asked : undefined;
}

/** What a stay in the room is begun with. */
interface Start {
	fragment: string;
	seed: Uint8Array;
	name: string;
}

export class CallSession {
	view = $state.raw<CallView>(idleView);
	/** This member is the organizer of a closed room and holds its key. */
	organizing = $state(false);
	/** The local preview; `null` while the camera is off or not requested. */
	local = $state.raw<MediaStream | null>(null);
	/** Device preferences of this browser's user, shared by all rooms (preferences.ts). */
	prefs = $state.raw<Preferences>(loadPreferences());
	/** Devices of this browser. They have names once access was allowed. */
	devices = $state.raw<DeviceLists>(noDevices);
	/** Whether the device list was requested yet; before that even missing access is unknown. */
	scanned = $state(false);
	/** Microphone track being sent, for its level and test; `null` before it is requested. */
	microphone = $state.raw<MediaStreamTrack | null>(null);
	/** A device that disappeared while in use; the user chooses another. */
	lost = $state.raw<Lost | null>(null);
	// What is off on entering is the person's choice too.
	micOn = $state(!this.prefs.joinMicOff);
	cameraOn = $state(!this.prefs.joinCameraOff);
	/**
	 * After the camera is turned on in a call: whether the others have the picture (`seen`), are
	 * waiting for it, or none left for too long (`unseen`).
	 */
	cameraSeen = $state<'seen' | 'waiting' | 'unseen'>('seen');
	/** True while the camera is being requested or released. */
	switching = $state(false);
	remote = $state.raw<MediaStream | null>(null);
	/** Relayed call: members whose frames opened and may be played, by leaf. */
	#tiles = $state.raw<Tile<MediaStreamTrack>[]>([]);
	/** Requested size of each other member, filled in by the screen. */
	readonly wants = new Wants();
	/** Relayed call: members on the stage. */
	get people(): Person<MediaStream>[] {
		return this.#people.list(this.#tiles, this.view.roster);
	}
	/** What this member's screen line receives. */
	#shown = $state.raw<Shown<MediaStreamTrack> | null>(null);
	#shownStream: { track: MediaStreamTrack; stream: MediaStream } | null = null;
	/** What this member presents: a screen (or window or tab), a document, or nothing. */
	presenting = $state<'screen' | 'document' | null>(null);
	/** Why the server refused the last request to present. */
	shareRefused = $state<Exclude<PresentAnswer, 'ok'> | null>(null);
	#presented: MediaStreamTrack | null = null;
	/** The presented document and its current page. */
	#document: ShownDocument | null = null;
	documentPage = $state<{ page: number; pages: number } | null>(null);
	/** Why the last document did not open. */
	documentFailed = $state<DocumentError['reason'] | null>(null);
	/** Name of the error if the browser could not capture the screen; `null` on success or cancel. */
	captureFailed = $state<string | null>(null);

	/**
	 * Another member's presentation while it may be shown: from the member the server names as
	 * presenter, with frames on the screen line that opened under that member's key, not on the
	 * relay's word.
	 */
	get presentation(): { stream: MediaStream; name: string; paused: boolean } | null {
		const shown = presentationOf(this.#shown, this.view);
		return (
			shown && { stream: this.#streamOf(shown.track), name: shown.name, paused: shown.paused }
		);
	}

	/** Whether the page shows this member's own screen; a document is always shown. */
	previewing = $state(false);

	/**
	 * This member's presentation before sending: the drawn document, or the screen while
	 * `previewing`.
	 */
	get ownShow(): MediaStream | null {
		const track = this.#presented;
		if (!this.presenting || !track) return null;
		if (this.presenting === 'screen' && !this.previewing) return null;
		if (this.#ownStream?.track !== track)
			this.#ownStream = { track, stream: new MediaStream([track]) };
		return this.#ownStream.stream;
	}
	#ownStream: { track: MediaStreamTrack; stream: MediaStream } | null = null;

	/** Name of another presenting member; `''` if unnamed or unknown. */
	get presenterName(): string | null {
		const presenter = this.view.presenter;
		if (presenter === null || this.view.presenting) return null;
		return this.view.roster.find((one) => one.member === presenter)?.name ?? '';
	}

	/** One stream per track; a new one would reset the element and flicker. */
	#streamOf(track: MediaStreamTrack): MediaStream {
		if (this.#shownStream?.track !== track) {
			this.#shownStream = { track, stream: new MediaStream([track]) };
		}
		return this.#shownStream.stream;
	}

	/** Presents a screen, window or tab. Must follow a user gesture, as the browser asks which. */
	async presentScreen(): Promise<void> {
		if (!this.#host || this.presenting) return;
		this.shareRefused = null;
		this.captureFailed = null;
		let stream: MediaStream;
		try {
			stream = await navigator.mediaDevices.getDisplayMedia(SCREEN_CAPTURE);
		} catch (error) {
			// Cancelling the picker is silent; a failed capture is reported.
			this.captureFailed = captureFailure(error);
			return;
		}
		const [track] = stream.getVideoTracks();
		if (track) await this.presentTrack(track, 'screen');
	}

	/** Presents a PDF page by page. */
	async presentDocument(file: File): Promise<void> {
		if (!this.#host || this.presenting) return;
		this.shareRefused = null;
		this.documentFailed = null;
		let shown: ShownDocument;
		try {
			const { openDocument } = await import('./document.ts');
			shown = await openDocument(file);
		} catch (error) {
			const reason = (error as Partial<DocumentError>).reason;
			this.documentFailed = reason ?? 'unreadable';
			return;
		}
		if (!(await this.presentTrack(shown.track, 'document'))) {
			shown.stop();
			return;
		}
		this.#document = shown;
		this.documentPage = { page: shown.page, pages: shown.pages };
	}

	/** Shows the page `by` pages from the current one; negative goes back. */
	async turnPage(by: number): Promise<void> {
		const shown = this.#document;
		if (!shown) return;
		await shown.go(shown.page + by);
		if (this.#document === shown) this.documentPage = { page: shown.page, pages: shown.pages };
	}

	/** Presents `track` if the server allows it, and stops the track otherwise. */
	async presentTrack(track: MediaStreamTrack, kind: 'screen' | 'document'): Promise<boolean> {
		const answer = (await this.#host?.present(track)) ?? 'not_inside';
		if (answer !== 'ok') {
			track.stop();
			this.shareRefused = answer;
			return false;
		}
		this.#presented = track;
		this.previewing = kind === 'screen' && showsNoMirror(track.getSettings().displaySurface);
		this.presenting = kind;
		// Covers the browser's own stop button.
		track.addEventListener('ended', this.#ended, { once: true });
		return true;
	}

	readonly #ended = () => void this.stopPresenting();

	/** Stops the presentation. */
	async stopPresenting(): Promise<void> {
		const track = this.#presented;
		this.#letGoPresented();
		if (track) await this.#host?.present(null);
	}

	#letGoPresented(): void {
		const track = this.#presented;
		this.#presented = null;
		this.presenting = null;
		this.#document?.stop();
		this.#document = null;
		this.documentPage = null;
		if (!track) return;
		track.removeEventListener('ended', this.#ended);
		track.stop();
	}

	frames = $state.raw<FrameCounts>(noFrames);
	timing = $state.raw<Timing>({});
	problem = $state<Problem | null>(null);
	busy = $state(false);
	/** This stay came with a founder key. */
	offered = $state(false);
	/** Connect through the relay only. */
	relayOnly = false;

	/** The sent stream: one audio and one video track, from the devices or blank. */
	#media: MediaStream | null = null;
	#blank: Blank | null = null;
	readonly #people = new People<MediaStreamTrack, MediaStream>(
		(tracks) => new MediaStream(tracks)
	);
	#host: CallHost | null = null;
	#worker: Worker | null = null;
	#pressedAt = 0;
	#disposed = false;
	/** Serializes device changes; two at once would race for the sender. */
	#changing: Promise<void> = Promise.resolve();
	readonly #rescan = () => void this.scan();

	/** Shows the camera preview before joining. Must follow a user gesture. */
	async preview(): Promise<void> {
		if (this.busy || this.#media || this.view.phase !== CallPhase.Idle) return;
		this.busy = true;
		this.problem = null;
		try {
			await this.#acquire();
		} catch (error) {
			this.problem = await this.#why(error);
		} finally {
			this.busy = false;
		}
	}

	/** Leaves of the speakers in talk mode; `null` while everybody may speak. */
	get talk(): number[] | null {
		return this.view.talk;
	}

	/** This member's leaf in the group, if joined. */
	get ownLeaf(): number | null {
		return this.view.roster.find((seat) => seat.own)?.leaf ?? null;
	}

	/** Talk mode is on and this member has no floor: the microphone stays muted. */
	get listening(): boolean {
		const talk = this.view.talk;
		const own = this.ownLeaf;
		return talk !== null && own !== null && !talk.includes(own);
	}

	/** Whether this member's hand is up. */
	get handUp(): boolean {
		const own = this.ownLeaf;
		return own !== null && this.view.hands.includes(own);
	}

	/** Raises or lowers the hand, a request to speak in talk mode. */
	raiseHand(up: boolean): void {
		this.#host?.raiseHand(up);
	}

	/**
	 * Turns talk mode on or off (organizer only). In talk mode only the organizer and chosen
	 * members speak.
	 */
	setTalk(on: boolean): void {
		if (!this.organizing) return;
		this.#host?.giveWord(on ? this.#speakerKeys(null, null) : null);
	}

	/** Gives or takes back the floor of the member at `leaf` (organizer only). */
	giveWord(leaf: number, give: boolean): void {
		if (!this.organizing || this.view.talk === null) return;
		this.#host?.giveWord(this.#speakerKeys(leaf, give));
	}

	/** Keys of the speakers besides the organizer, with `leaf` added or removed. */
	#speakerKeys(leaf: number | null, give: boolean | null): Uint8Array[] {
		const keep = (this.view.talk ?? []).filter((one) => one !== leaf);
		const talk = leaf !== null && give === true ? [...keep, leaf] : keep;
		return this.view.roster
			.filter((seat) => !seat.own && talk.includes(seat.leaf))
			.map((seat) => seat.key);
	}

	/** The device and stream stay open; muted audio is sent as silence. */
	setMic(on: boolean): void {
		this.micOn = on;
		this.#hear();
	}

	/** Turning the camera off releases the device and sends a blank picture. */
	async setCamera(on: boolean): Promise<void> {
		if (this.switching || on === this.cameraOn) return;
		this.cameraOn = on;
		const media = this.#media;
		if (!media) return;
		this.switching = true;
		if (this.problem === 'devices') this.problem = null;
		try {
			if (on) {
				// Opening the device can take a while, so waiting is shown from the press.
				if (this.people.length > 0) this.cameraSeen = 'waiting';
				const asked = await this.#ask(false, true);
				// The stay may have ended during the request.
				if (this.#media !== media) {
					this.cameraSeen = 'seen';
					return stop(asked);
				}
				const blank = this.#blank;
				this.#blank = null;
				const [track] = asked.getVideoTracks();
				const before = (await this.#host?.keyFrames()) ?? 0;
				await this.#send(media, track);
				this.#watch(track, 'camera');
				blank?.stop();
				void this.#awaitPicture(media, before);
			} else {
				this.cameraSeen = 'seen';
				this.#blank = blankPicture();
				await this.#send(media, this.#blank.track);
			}
		} catch {
			this.cameraOn = false;
			this.cameraSeen = 'seen';
			this.problem = 'devices';
		} finally {
			this.switching = false;
			this.#see();
		}
	}

	/**
	 * After the camera is turned on, shows `waiting` until a key frame of the picture has left
	 * the browser, and `unseen` if none left within [`SEEN_LIMIT_MS`]. Does nothing without other
	 * members.
	 */
	async #awaitPicture(media: MediaStream, before: number): Promise<void> {
		const host = this.#host;
		if (!host || this.people.length === 0) {
			this.cameraSeen = 'seen';
			return;
		}
		this.cameraSeen = 'waiting';
		const started = performance.now();
		for (;;) {
			await new Promise((done) => setTimeout(done, 250));
			if (this.#media !== media || !this.cameraOn) return;
			const state = pictureState(before, await host.keyFrames(), performance.now() - started);
			if (state === 'seen') {
				// The sent key frame still has to arrive and be decoded.
				await new Promise((done) => setTimeout(done, SEEN_GRACE_MS));
				if (this.#media !== media || !this.cameraOn) return;
			}
			this.cameraSeen = state;
			if (state !== 'waiting' || performance.now() - started > SEEN_LIMIT_MS * 2) return;
		}
	}

	/** Reads the device list. Names appear only after access is allowed. */
	async scan(): Promise<void> {
		try {
			const lists = listDevices(await navigator.mediaDevices.enumerateDevices());
			this.devices = lists;
			// A missing speaker is forgotten in favour of the system default.
			if (
				lists.named &&
				this.prefs.speaker !== SYSTEM &&
				!isListed(lists.speakers, this.prefs.speaker)
			) {
				this.#keep({ speaker: SYSTEM });
			}
		} catch {
			this.devices = noDevices;
		}
		this.scanned = true;
	}

	/** Switches the microphone. A muted microphone stays muted. */
	async chooseMicrophone(id: string): Promise<void> {
		this.#keep({ microphone: id });
		if (this.lost?.kind === 'microphone') this.lost = null;
		await this.#serial(() => this.#swapMicrophone());
	}

	/** Switches the camera. While the camera is off the choice is only stored. */
	async chooseCamera(id: string): Promise<void> {
		this.#keep({ camera: id });
		if (this.lost?.kind === 'camera') {
			this.lost = null;
			await this.setCamera(true);
			return;
		}
		if (!this.cameraOn || !this.#media) return;
		await this.#serial(() => this.#swapCamera());
	}

	/** Switches to the next camera, on a phone. */
	async turnToNextCamera(): Promise<void> {
		const cameras = this.devices.cameras;
		const next = nextCamera(cameras, this.prefs.camera || (cameras[0]?.id ?? SYSTEM));
		if (next !== null) await this.chooseCamera(next);
	}

	chooseSpeaker(id: string): void {
		this.#keep({ speaker: id });
	}

	setVolume(volume: number): void {
		this.#keep({ volume: clampVolume(volume) });
	}

	/** Changes audio processing, in place where the browser allows it. */
	async setProcessing(key: 'noise' | 'echo' | 'gain', on: boolean): Promise<void> {
		this.#keep(key === 'noise' ? { noise: on } : key === 'echo' ? { echo: on } : { gain: on });
		const track = this.microphone;
		if (!track) return;
		await this.#serial(async () => {
			try {
				await track.applyConstraints(this.#audioConstraints());
			} catch {
				await this.#swapMicrophone();
			}
		});
	}

	setSeeSelf(on: boolean): void {
		this.#keep({ seeSelf: on });
	}

	/** Sets what is off on joining. Before joining the preview toggles follow it. */
	setJoinOff(kind: 'microphone' | 'camera', off: boolean): void {
		this.#keep(kind === 'microphone' ? { joinMicOff: off } : { joinCameraOff: off });
		if (this.view.phase !== CallPhase.Idle) return;
		if (kind === 'microphone') this.setMic(!off);
		else void this.setCamera(!off);
	}

	/** Requests camera and microphone and joins. Must follow a user gesture. */
	async join(invitation: Invitation, name = ''): Promise<void> {
		if (this.busy || this.view.phase !== CallPhase.Idle) return;
		this.busy = true;
		this.problem = null;
		this.timing = {};
		this.#pressedAt = performance.now();
		try {
			if (!supportsFrameTransforms()) {
				this.problem = 'unsupported';
				return;
			}
			try {
				await loadCore();
			} catch {
				this.problem = 'core';
				return;
			}
			let stream: MediaStream | null;
			try {
				stream = this.#media ?? (await this.#acquire());
			} catch (error) {
				this.problem = await this.#why(error);
				return;
			}
			if (!stream) return;
			this.#host?.dispose();
			const room = invitation.room();
			// The organizer of a closed room proves it to the server with its key.
			const organizer = invitation.organizer();
			const seed = organizer ? organizerSeed(room) : null;
			this.organizing = Boolean(organizer && seed);
			const message = invitation.hostMessage();
			let host: Uint8Array | null = null;
			try {
				if (organizer && seed && message) {
					host = await signAsOrganizer(seed, organizer, message);
				}
			} catch {
				this.problem = 'key';
				this.#release();
				return;
			}
			// The page may have been left meanwhile, which stopped the camera.
			if (this.#disposed) return;
			const founder = founderKey();
			const start = { fragment: invitation.fragment(), seed: seed ?? seedFor(room), name };
			this.#host = this.#hostFor(
				stream,
				phoenixControl(invitation.accessPass(), host, founder),
				start
			);
			this.offered = founder !== null;
			this.#host.join(room);
		} finally {
			this.busy = false;
		}
	}

	leave(): void {
		this.#host?.leave();
	}

	/** Joins an unopened room again, with the founder key. */
	async open(invitation: Invitation, name: string, key: string): Promise<void> {
		keepFounderKey(key);
		this.leave();
		await this.join(invitation, name);
	}

	/** Removes the other member from the room. */
	exclude(): void {
		this.#host?.exclude();
	}

	/** Removes a group member from the room by its server number. */
	excludeMember(member: number): void {
		this.#host?.excludeMember(member);
	}

	/** Admits or refuses a member who knocks. */
	answerKnock(letIn: boolean): void {
		this.#host?.answerKnock(letIn);
	}

	/** Records that the first remote picture is on screen. */
	showedRemoteFrame(): void {
		if (this.timing.firstFrame === undefined) this.#note('firstFrame');
	}

	dispose(): void {
		this.#disposed = true;
		this.#host?.dispose();
		this.#host = null;
		this.#release();
	}

	#keep(change: Partial<Preferences>): void {
		this.prefs = { ...this.prefs, ...change };
		keepPreferences(this.prefs);
	}

	#audioConstraints(): MediaTrackConstraints {
		const { microphone, noise, echo, gain } = this.prefs;
		return {
			...(microphone ? { deviceId: { exact: microphone } } : {}),
			noiseSuppression: noise,
			echoCancellation: echo,
			autoGainControl: gain
		};
	}

	#videoConstraints(): MediaTrackConstraints {
		const { camera } = this.prefs;
		// 720 lines, for the three layers of a relayed call; a weaker camera gives what it has.
		return camera ? { ...CAMERA, deviceId: { exact: camera } } : { ...CAMERA };
	}

	/**
	 * Requests the chosen devices. A device from an earlier visit may be gone: the choice is then
	 * dropped for the system default. That is not a device lost in use, which is reported in
	 * `lost`.
	 */
	async #ask(audio: boolean, video: boolean): Promise<MediaStream> {
		const wanted = (): MediaStreamConstraints => ({
			audio: audio ? this.#audioConstraints() : false,
			video: video ? this.#videoConstraints() : false
		});
		try {
			return await navigator.mediaDevices.getUserMedia(wanted());
		} catch (error) {
			const missing =
				error instanceof DOMException &&
				(error.name === 'OverconstrainedError' || error.name === 'NotFoundError');
			const chosen =
				(audio && this.prefs.microphone !== SYSTEM) ||
				(video && this.prefs.camera !== SYSTEM);
			if (!missing || !chosen) throw error;
			this.#keep({
				...(audio ? { microphone: SYSTEM } : {}),
				...(video ? { camera: SYSTEM } : {})
			});
			return await navigator.mediaDevices.getUserMedia(wanted());
		}
	}

	/** Describes a refusal: no access, no camera or no microphone. */
	async #why(error: unknown): Promise<Problem> {
		if (error instanceof DOMException && error.name === 'NotFoundError') {
			try {
				const there = await navigator.mediaDevices.enumerateDevices();
				if (!there.some((device) => device.kind === 'audioinput'))
					return 'microphone-missing';
				if (this.cameraOn && !there.some((device) => device.kind === 'videoinput')) {
					// The next join proceeds without video, as the message says.
					this.cameraOn = false;
					return 'camera-missing';
				}
			} catch {
				// The device list is unavailable too; only the refusal is known.
			}
		}
		return 'devices';
	}

	/** Serializes device changes. */
	#serial(work: () => Promise<void>): Promise<void> {
		this.#changing = this.#changing.then(work).catch(() => undefined);
		return this.#changing;
	}

	/** Applies the chosen microphone to the sent stream and the preview, keeping the mute state. */
	async #swapMicrophone(): Promise<void> {
		const media = this.#media;
		if (!media) return;
		if (this.problem === 'devices') this.problem = null;
		try {
			const asked = await this.#ask(true, false);
			if (this.#media !== media) return stop(asked);
			const [track] = asked.getAudioTracks();
			// Set before sending, so that a microphone chosen while muted is never heard.
			track.enabled = this.micOn;
			const before = media.getAudioTracks();
			for (const old of before) media.removeTrack(old);
			media.addTrack(track);
			this.microphone = track;
			this.#watch(track, 'microphone');
			try {
				await this.#host?.sound(track);
			} finally {
				for (const old of before) old.stop();
			}
		} catch {
			this.problem = 'devices';
		} finally {
			void this.scan();
		}
	}

	/** Replaces the sent camera with the chosen one. */
	async #swapCamera(): Promise<void> {
		const media = this.#media;
		if (!media || !this.cameraOn) return;
		this.switching = true;
		if (this.problem === 'devices') this.problem = null;
		try {
			const asked = await this.#ask(false, true);
			if (this.#media !== media) return stop(asked);
			const [track] = asked.getVideoTracks();
			await this.#send(media, track);
			this.#watch(track, 'camera');
		} catch {
			this.problem = 'devices';
		} finally {
			this.switching = false;
			this.#see();
			void this.scan();
		}
	}

	/**
	 * Reports a device that ends by itself (stopping a track does not fire this). A lost camera
	 * is replaced by the blank picture so that the connection continues. No other device is
	 * picked silently.
	 */
	#watch(track: MediaStreamTrack, kind: Lost['kind']): void {
		const name = track.label;
		track.addEventListener(
			'ended',
			() => {
				const media = this.#media;
				if (!media?.getTracks().includes(track)) return;
				this.lost = { kind, name };
				if (kind !== 'camera') return;
				this.cameraOn = false;
				this.#blank = blankPicture();
				void this.#send(media, this.#blank.track).finally(() => this.#see());
			},
			{ once: true }
		);
	}

	/** Requests the microphone and, if on, the camera; `null` if the page was left. */
	async #acquire(): Promise<MediaStream | null> {
		const media = await this.#ask(true, this.cameraOn);
		if (this.#disposed) {
			stop(media);
			return null;
		}
		if (!this.cameraOn) {
			this.#blank = blankPicture();
			media.addTrack(this.#blank.track);
		}
		this.#media = media;
		this.lost = null;
		const [microphone] = media.getAudioTracks();
		this.microphone = microphone;
		this.#watch(microphone, 'microphone');
		for (const camera of this.cameraOn ? media.getVideoTracks() : [])
			this.#watch(camera, 'camera');
		this.#hear();
		this.#see();
		// Device names and change events are available now.
		void this.scan();
		navigator.mediaDevices.addEventListener('devicechange', this.#rescan);
		return media;
	}

	/** Replaces the sent picture, then releases the previous one. */
	async #send(media: MediaStream, track: MediaStreamTrack): Promise<void> {
		const before = media.getVideoTracks();
		for (const old of before) media.removeTrack(old);
		media.addTrack(track);
		try {
			await this.#host?.picture(track);
		} finally {
			for (const old of before) old.stop();
		}
	}

	#hear(): void {
		// Without the floor nobody plays this member's audio; the microphone stays muted.
		const on = this.micOn && !this.listening;
		for (const track of this.#media?.getAudioTracks() ?? []) track.enabled = on;
	}

	#see(): void {
		const camera = this.cameraOn ? (this.#media?.getVideoTracks() ?? []) : [];
		this.local = camera.length > 0 ? new MediaStream(camera) : null;
	}

	#hostFor(stream: MediaStream, control: Control, start: Start): CallHost {
		return new CallHost({
			control,
			clock,
			rooms: this.#rooms(() => start),
			peers: browserPeers({
				stream,
				worker: () => {
					if (!this.#worker) throw new Error('no room to protect a connection');
					return this.#worker;
				},
				remote: (remote) => (this.remote = remote),
				relayOnly: this.relayOnly,
				// A media relay behind this site's proxy, if the server reports one.
				group: {
					endpoint: '/relay',
					tiles: (tiles) => (this.#tiles = tiles),
					wants: this.wants
				},
				shown: (screen) => (this.#shown = screen)
			}),
			changed: (view) => this.#changed(view)
		});
	}

	/** One worker per stay; its group and keys end with it. */
	#rooms(start: () => Start): Rooms {
		return {
			open: (events) => {
				const worker = spawnRoomWorker();
				this.#worker = worker;
				this.frames = noFrames;
				const tell = (message: ToWorker) => worker.postMessage(message);
				const broken = () => events({ type: 'failed', problem: 'broken' });
				worker.addEventListener('message', ({ data }: MessageEvent<FromWorker>) => {
					if (data.type === 'room') events(data.event);
					if (data.type === 'broken') broken();
					if (data.type === 'frames') {
						const { sealed, opened, dropped, waited } = data;
						this.frames = { sealed, opened, dropped, waited };
					}
				});
				worker.addEventListener('error', broken);
				tell({ type: 'start', ...start(), rekeyAfterMs: developmentRekey() });
				return {
					tell: (input: RoomInput) => tell({ type: 'input', input }),
					close: () => {
						worker.terminate();
						if (this.#worker === worker) this.#worker = null;
					}
				};
			}
		};
	}

	#changed(view: CallView): void {
		this.view = view;
		this.#hear();
		// The screen line requests the presenter's screen from the relay.
		const presenter =
			view.presenter === null || view.presenting
				? undefined
				: view.roster.find((one) => one.member === view.presenter && !one.own);
		this.wants.present(presenter?.leaf ?? null);
		// The server gave the presentation to another or to nobody, so this one stops.
		if (!view.presenting && this.#presented) this.#letGoPresented();
		if (view.phase === CallPhase.InCall && this.timing.joined === undefined)
			this.#note('joined');
		if (view.secured !== null && this.timing.secured === undefined) this.#note('secured');
		if (view.peer === PeerStatus.Connected && this.timing.connected === undefined) {
			this.#note('connected');
		}
		if (view.peer === PeerStatus.Alone) {
			this.remote = null;
			this.#tiles = [];
		}
		if (view.phase === CallPhase.Idle) this.#release();
	}

	#note(step: keyof Timing): void {
		this.timing = { ...this.timing, [step]: Math.round(performance.now() - this.#pressedAt) };
	}

	#release(): void {
		if (this.#media) stop(this.#media);
		this.#media = null;
		this.#blank?.stop();
		this.#blank = null;
		this.local = null;
		this.remote = null;
		this.#tiles = [];
		this.#shown = null;
		this.#letGoPresented();
		this.microphone = null;
		this.lost = null;
		navigator.mediaDevices?.removeEventListener('devicechange', this.#rescan);
	}
}

function stop(stream: MediaStream): void {
	for (const track of stream.getTracks()) track.stop();
}
