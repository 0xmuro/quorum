// SPDX-License-Identifier: AGPL-3.0-only

// All interface text as one type each language implements, so a missing or misshapen string fails
// to compile. States are named by the core and room; lib/ui/texts.ts picks their words. Names get
// no gender.

import type { Problem } from '#lib/call/session.svelte.ts';
import type { DeviceKind } from '#lib/call/devices.ts';
import type { Failure } from '#lib/core/pkg/quorum.js';
import type { RoomProblem } from '#lib/room/messages.ts';
import type { Code } from './language.ts';

export type LinkProblem = 'missing' | 'damaged' | 'newer' | 'elsewhere' | 'core';

export interface Messages {
	code: Code;
	/** Skip link. */
	skip: string;
	common: {
		close: string;
		chooseAnother: string;
		invitationLink: string;
		cameraOff: string;
		you: string;
	};
	/** Tab title per screen. */
	titles: { start: string; join: string; waiting: string; call: string; unusable: string };
	start: {
		heading: string;
		create: string;
		manual: string;
		manualNote: string;
		linkPlaceholder: string;
		enter: string;
		pasteNote: string;
		appearance: string;
		problems: Record<'core' | 'key' | 'foreign' | 'none', string>;
	};
	unusable: { heading: string; home: string };
	join: {
		ready: string;
		closedHosting: string;
		closedGuest: string;
		thisIsYou: string;
		showCamera: string;
		cameraNote: string;
		name: string;
		join: string;
		invite: string;
		devices: string;
		options: string;
		relayed: string;
		relayHide: string;
	};
	founder: {
		unopened: string;
		wrong: string;
		mine: string;
		key: string;
		note: string;
		malformed: string;
		open: string;
		stop: string;
		forget: string;
	};
	waiting: { heading: string; organizerSees: string; memberSees: string; stop: string };
	call: {
		meeting: string;
		closedMeeting: string;
		controls: string;
		participant: string;
		/** Tile whose video the relay paused. */
		paused: string;
		/** Presenting a screen, window, tab or document. */
		share: string;
		shareScreen: string;
		shareDocument: string;
		stopSharing: string;
		youShowScreen: string;
		youShowDocument: string;
		previewOwn: string;
		showTools: string;
		zoomIn: string;
		zoomOut: string;
		zoomLevel: (percent: number) => string;
		zoomHint: string;
		fullscreen: string;
		exitFullscreen: string;
		pinShow: string;
		unpinShow: string;
		pictureInPicture: string;
		/** Stage label of the presenter; an empty name is unknown. */
		shows: (name: string) => string;
		presentationPaused: string;
		/** Why presenting cannot start now. */
		someoneShows: (name: string) => string;
		onlyOrganizerShows: string;
		shareFailed: string;
		captureFailed: (name: string) => string;
		cameraStarting: string;
		cameraUnseen: string;
		people: string;
		hand: string;
		handDown: string;
		startTalk: string;
		endTalk: string;
		talkStarted: string;
		talkListening: string;
		raisedHands: string;
		speaking: string;
		listening: string;
		giveWord: string;
		takeWord: string;
		organizer: string;
		micShut: string;
		page: (page: number, pages: number) => string;
		previousPage: string;
		nextPage: string;
		documentFailed: { too_big: string; unreadable: string; empty: string; unsupported: string };
		removedClosed: string;
		removedOpen: string;
		copyLink: string;
		more: string;
		invite: string;
		settings: string;
		flipCamera: string;
		hideSelf: string;
		showSelf: string;
		remove: string;
		leave: string;
		muted: string;
		copied: string;
		knock: { nobody: string; wants: string; unverified: string; letIn: string; no: string };
	};
	invite: { title: string; note: string; copy: string; copied: string };
	shield: { label: string; protects: string; limits: string };
	toggles: {
		microphone: string;
		camera: string;
		chooseMicrophone: string;
		chooseCamera: string;
		microphoneAndSpeaker: string;
		speaker: string;
		speakerInSystem: string;
		cameraWhileOff: string;
		soundSettings: string;
		videoSettings: string;
		/** Hover hint: name and keys. */
		withKeys: (name: string, keys: string) => string;
	};
	devices: {
		/** System default device, with its name if known. */
		system: (name: string) => string;
		/** Name of an unnamed device, followed by its position. */
		names: Record<DeviceKind, string>;
	};
	settings: {
		title: string;
		sections: string;
		tabs: { sound: string; video: string; general: string };
		allow: string;
		again: string;
		askAccess: string;
		deniedAccess: string;
		noAccess: string;
		microphone: string;
		noMicrophone: string;
		level: string;
		levelNoAccess: string;
		levelMuted: string;
		levelLive: string;
		record: { idle: string; recording: string; playing: string };
		noRecorder: string;
		recordFailed: string;
		recordNote: string;
		offOnJoin: string;
		speaker: string;
		noSpeaker: string;
		speakerElsewhere: string;
		volume: string;
		test: string;
		testing: string;
		processing: string;
		noise: string;
		noiseHint: string;
		echo: string;
		echoHint: string;
		gain: string;
		gainHint: string;
		camera: string;
		noCamera: string;
		cameraNotOn: string;
		choiceKept: string;
		seeSelf: string;
	};
	general: {
		title: string;
		language: string;
		theme: string;
		system: string;
		light: string;
		dark: string;
		keys: string;
		keyMicrophone: string;
		keyCamera: string;
		keyClose: string;
	};
	stay: {
		idle: string;
		joining: string;
		waitingOpen: string;
		waitingClosed: string;
		agreeing: string;
		alone: string;
		connecting: string;
		connected: string;
	};
	problems: {
		links: Record<LinkProblem, string>;
		session: Record<Problem, string>;
		rooms: Record<RoomProblem, string>;
		failures: Record<Exclude<Failure, Failure.None>, string>;
		organizerNoAnswer: string;
		retry: string;
		relay: string;
		controlLost: string;
		/** A device lost in use; asks to choose another. */
		lost: (kind: 'microphone' | 'camera', name: string) => string;
	};
}
