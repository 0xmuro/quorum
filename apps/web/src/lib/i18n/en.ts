// SPDX-License-Identifier: AGPL-3.0-only

// English interface strings: plain and short; names are not gendered.

import { Failure } from '#lib/core/pkg/quorum.js';
import type { Messages } from './messages.ts';

const NOT_LOADED = 'Part of the app did not load. Reload the page.';

export const en: Messages = {
	code: 'en',
	skip: 'Skip to content',
	common: {
		close: 'Close',
		chooseAnother: 'Choose another',
		invitationLink: 'Invitation link',
		cameraOff: 'The camera is off',
		you: 'You'
	},
	titles: {
		start: 'Quorum',
		join: 'Quorum: join',
		waiting: 'Quorum: waiting',
		call: 'Quorum: meeting',
		unusable: 'Quorum: the link does not open'
	},
	start: {
		heading: 'New meeting',
		create: 'Create meeting',
		manual: 'Let people in manually',
		manualNote:
			'Only you can let people in, and only from this browser: the organizer’s key stays in it.',
		linkPlaceholder: 'Meeting link',
		enter: 'Join',
		pasteNote: 'A link pasted here does not go into the browser history.',
		appearance: 'Theme and language',
		problems: {
			core: NOT_LOADED,
			key: 'This browser cannot create or keep the key of a closed meeting.',
			foreign: 'This link points to another server.',
			none: 'This is not an invitation link.'
		}
	},
	unusable: { heading: 'You can’t join', home: 'Home' },
	join: {
		ready: 'Ready to join?',
		closedHosting: 'Closed meeting: you let people in.',
		closedGuest: 'Closed meeting: the organizer lets people in.',
		thisIsYou: 'This is you',
		showCamera: 'Show camera',
		cameraNote: 'The camera and microphone also turn on when you press “Join”.',
		name: 'Your name',
		join: 'Join',
		invite: 'Invite by link',
		devices: 'Sound and video',
		options: 'Joining options',
		relayed: 'The call will go through the server only.',
		relayHide:
			'Hide my network address from the other person: the call goes through the server.'
	},
	founder: {
		unopened: 'The host has not opened the room yet. You will join as soon as they do.',
		wrong: 'This host key does not open rooms here.',
		mine: 'I am the host',
		key: 'Host key',
		note: 'The key is given by whoever runs this server. This browser will remember it.',
		malformed: 'A host key is 43 letters, digits, “-” and “_”.',
		open: 'Open the room',
		stop: 'Stop waiting',
		forget: 'Forget the host key'
	},
	waiting: {
		heading: 'Waiting to be let in',
		organizerSees: 'The organizer will see your request.',
		memberSees: 'A member of the meeting will see your request.',
		stop: 'Stop waiting'
	},
	call: {
		meeting: 'Meeting',
		closedMeeting: 'Closed meeting',
		controls: 'Call controls',
		participant: 'Other person',
		paused: 'Video paused: the connection is too slow',
		share: 'Share',
		shareScreen: 'Screen, window or tab',
		shareDocument: 'PDF document',
		stopSharing: 'Stop sharing',
		youShowScreen: 'You are sharing your screen',
		youShowDocument: 'You are sharing a document',
		previewOwn: 'See what you share',
		showTools: 'Shared screen',
		zoomIn: 'Zoom in',
		zoomOut: 'Zoom out',
		zoomLevel: (percent) => `${percent}%`,
		zoomHint: 'Drag the picture to move it. Double tap: 100%',
		fullscreen: 'Full screen',
		exitFullscreen: 'Exit full screen',
		pinShow: 'Pin the shared screen',
		unpinShow: 'Unpin the shared screen',
		pictureInPicture: 'Picture in picture',
		shows: (name) => `${name || 'The other person'} is sharing`,
		presentationPaused: 'Sharing paused: the connection is too slow',
		someoneShows: (name) => (name ? `${name} is sharing now` : 'Someone else is sharing now'),
		onlyOrganizerShows: 'In a closed meeting the organizer shares',
		shareFailed: 'Could not start sharing',
		captureFailed: (name) =>
			`The browser could not give the screen (${name}). The system's picker may not have opened.`,
		cameraStarting: 'Camera is starting: the others will see it in a moment',
		cameraUnseen:
			'Nobody sees your camera yet. Check the connection or turn the camera off and on',
		people: 'People',
		hand: 'Raise hand',
		handDown: 'Lower hand',
		startTalk: 'Start the talk',
		endTalk: 'End the talk',
		talkStarted: 'Talk mode: the organizer and those given the word speak',
		talkListening: 'Talk mode: raise your hand to ask for the word',
		raisedHands: 'Hands raised',
		speaking: 'Speaking',
		listening: 'Listening',
		giveWord: 'Give the word',
		takeWord: 'Take the word',
		organizer: 'organizer',
		micShut: 'The microphone is shut: the word is the organizer’s',
		page: (page, pages) => `Page ${page} of ${pages}`,
		previousPage: 'Previous page',
		nextPage: 'Next page',
		documentFailed: {
			too_big: 'The file is larger than 100 MB',
			unreadable: 'This file does not open as a PDF',
			empty: 'The document has no pages',
			unsupported: 'This browser cannot draw the document apart from the call'
		},
		removedClosed:
			'The participant was removed. The link is the same, and you still decide who comes in.',
		removedOpen:
			'The participant was removed. The link is the same, but now you decide who comes in.',
		copyLink: 'Copy link',
		more: 'More',
		invite: 'Invite by link',
		settings: 'Settings',
		flipCamera: 'Switch camera',
		hideSelf: 'Hide my video',
		showSelf: 'Show my video',
		remove: 'Remove participant',
		leave: 'Leave',
		muted: 'You cannot be heard',
		copied: 'Link copied',
		knock: {
			nobody: 'Someone with no name',
			wants: 'wants to join',
			unverified: 'The name is not verified.',
			letIn: 'Let in',
			no: 'No'
		}
	},
	invite: {
		title: 'Invite by link',
		note: 'Anyone who has the link can ask to join the meeting.',
		copy: 'Copy',
		copied: 'Copied'
	},
	shield: {
		label: 'Call protection',
		protects:
			'Sound and video are encrypted on the participants’ devices. The server has no keys.',
		limits: 'Anyone who has the link can ask to join. The server knows who is connected, from where and for how long. It also sends this page: if it swaps the page’s code, encryption will not protect you. Neither of these is checked yet.'
	},
	toggles: {
		microphone: 'Microphone',
		camera: 'Camera',
		chooseMicrophone: 'Choose microphone',
		chooseCamera: 'Choose camera',
		microphoneAndSpeaker: 'Microphone and speaker',
		speaker: 'Speaker',
		speakerInSystem: 'The speaker is chosen in the device settings.',
		cameraWhileOff: 'The camera is off. The choice is kept until you turn it on.',
		soundSettings: 'Sound settings',
		videoSettings: 'Video settings',
		withKeys: (name, keys) => `${name} (${keys})`
	},
	devices: {
		system: (name) => (name ? `System default (${name})` : 'System default'),
		names: { microphone: 'Microphone', camera: 'Camera', speaker: 'Speaker' }
	},
	settings: {
		title: 'Settings',
		sections: 'Settings sections',
		tabs: { sound: 'Sound', video: 'Video', general: 'General' },
		allow: 'Allow access',
		again: 'Check again',
		askAccess:
			'To choose devices and test the sound, allow access to the microphone and camera.',
		deniedAccess:
			'No access to the microphone and camera. Allow access in the browser settings: without it devices are not shown and sound cannot be tested.',
		noAccess: 'No access',
		microphone: 'Microphone',
		noMicrophone: 'No microphone',
		level: 'Microphone level',
		levelNoAccess: 'No access to the microphone: the level cannot be shown.',
		levelMuted: 'The microphone is off and you cannot be heard. Turn it on to test.',
		levelLive: 'Speak: the bars should move.',
		record: {
			idle: 'Record and play back',
			recording: 'Speak…',
			playing: 'Playing the recording…'
		},
		noRecorder: 'This browser cannot record sound.',
		recordFailed: 'Could not record and play back. Try again.',
		recordNote: 'The recording does not leave the device and is erased.',
		offOnJoin: 'Turn off when joining',
		speaker: 'Speaker',
		noSpeaker: 'No speaker',
		speakerElsewhere:
			'The speaker is chosen in the device settings: this browser does not let you change it here.',
		volume: 'Volume',
		test: 'Test speaker',
		testing: 'Playing sound…',
		processing: 'Sound processing',
		noise: 'Noise suppression',
		noiseHint: 'Removes background noise',
		echo: 'Echo cancellation',
		echoHint: 'Keeps the speakers’ sound out of the microphone',
		gain: 'Automatic gain',
		gainHint: 'Evens out the loudness of your voice',
		camera: 'Camera',
		noCamera: 'No camera',
		cameraNotOn: 'The camera is not on yet',
		choiceKept: 'The choice is kept until the camera is turned on.',
		seeSelf: 'See myself in the call'
	},
	general: {
		title: 'Theme and language',
		language: 'Language',
		theme: 'Theme',
		system: 'System default',
		light: 'Light',
		dark: 'Dark',
		keys: 'Keyboard shortcuts',
		keyMicrophone: 'Microphone',
		keyCamera: 'Camera',
		keyClose: 'Close the window'
	},
	stay: {
		idle: 'You are not in a meeting',
		joining: 'Joining…',
		waitingOpen: 'Waiting to be let in',
		waitingClosed: 'Waiting for the organizer to let you in',
		agreeing: 'Agreeing on keys…',
		alone: 'Waiting for the other person',
		connecting: 'Connecting…',
		connected: 'Connected'
	},
	problems: {
		links: {
			missing: 'An invitation link is needed: an address alone does not let you in.',
			damaged: 'The link is damaged. Ask for the invitation again.',
			newer: 'The link was made by a newer version. Reload the page.',
			elsewhere: 'This invitation is for another meeting.',
			core: NOT_LOADED
		},
		session: {
			unsupported:
				'This browser cannot encrypt sound and video. Open the link in a recent Chrome, Firefox or Safari.',
			core: NOT_LOADED,
			devices: 'No access to the camera and microphone. Allow them in the browser settings.',
			'camera-missing': 'No camera found. Connect one or join without video.',
			'microphone-missing':
				'No microphone found. Connect one: without it you will not be heard.',
			key: 'Could not use the organizer’s key of this meeting.'
		},
		rooms: {
			noAnswer: 'Nobody let you in.',
			refused: 'This link no longer lets people in: it was replaced. Ask for a new one.',
			excluded: 'You were removed from the meeting.',
			replaced: 'The meeting went on without this tab. Join again.',
			declined: 'You were not let into the meeting.',
			taken: 'Others are using the meeting right now. Try again shortly.',
			outOfStep: 'This tab fell behind the meeting. Join again.',
			broken: 'The meeting’s keys could not be renewed. Join again.',
			elsewhere:
				'You opened this meeting as the organizer in another window: the conversation continues there.',
			changed: 'The server now carries calls another way. Join again.'
		},
		failures: {
			[Failure.JoinTimedOut]: 'The server did not answer.',
			[Failure.ControlFailed]: 'Cannot reach the server.',
			[Failure.RoomFull]: 'The meeting is full: for now only two people can be in it.',
			[Failure.ServerBusy]: 'The server is busy. Try again shortly.',
			[Failure.InvalidRoom]: 'The server does not accept this meeting.',
			[Failure.NotAdmitted]: 'This link does not open this meeting.',
			[Failure.PeerTimedOut]: 'Could not connect to the other person in time.',
			[Failure.MediaFailed]: 'The connection to the other person was lost.',
			[Failure.BadDescription]:
				'The other person’s browser sent something that cannot be connected with.',
			[Failure.Busy]: 'You are already joining or already in a meeting.',
			[Failure.NotInRoom]: 'You are not in a meeting.'
		},
		organizerNoAnswer: 'The organizer did not let you in.',
		retry: 'Trying again.',
		relay: 'The call was to go through the server only: it may have no relay.',
		controlLost: 'The connection to the server was lost. Trying again.',
		lost: (kind, name) => {
			const device = kind === 'camera' ? 'Camera' : 'Microphone';
			const named = name.trim() ? ` “${name.trim()}”` : '';
			return `${device}${named} was disconnected. Choose another.`;
		}
	}
};
