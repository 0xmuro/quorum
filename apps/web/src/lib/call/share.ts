// SPDX-License-Identifier: AGPL-3.0-only

// How a screen, window, tab or document is sent: a second video on its own line through the same
// frame transform as the camera, so relays and servers never see its content.
//
// A screen mostly shows text, which Chrome makes unreadable if it may lower resolution for smooth
// motion. The track therefore declares detail (`contentHint`) and the browser lowers the frame rate
// instead (without it 1920x1080 dropped to 480x270).

/** The screen line's slot number on a relay connection, as the relay numbers it. */
export const SCREEN_SLOT = 7;

/** Screen encoding: at most 2.5 Mbit/s, prioritised over the camera on a narrow link. */
export const SCREEN_ENCODING: RTCRtpEncodingParameters = {
	maxBitrate: 2_500_000,
	priority: 'high',
	networkPriority: 'high'
};

/** An encoding with temporal layers, not yet in the DOM types. */
export type LayeredEncoding = RTCRtpEncodingParameters & { scalabilityMode?: string };

/**
 * Screen temporal layering: three layers, so a relay can drop the upper ones for a narrow
 * viewer instead of pausing. Not used between peers.
 */
export const SCREEN_TIERS = 'L1T3';

/**
 * Whether the page requests them. Off: on fast scrolling text three layers cost 2.3 times the
 * bytes of one (1.2 against 0.5 Mbit/s) without fewer freezes. The relay supports them.
 */
export const ASK_FOR_TIERS = false;

/**
 * Adds the relay screen line, with temporal layers if `tiers`; a browser that rejects them
 * gets one layer.
 */
export function addScreenLine(
	connection: RTCPeerConnection,
	tiers = ASK_FOR_TIERS
): RTCRtpTransceiver {
	if (!tiers) {
		return connection.addTransceiver('video', {
			direction: 'sendonly',
			sendEncodings: [{ ...SCREEN_ENCODING }]
		});
	}
	try {
		return connection.addTransceiver('video', {
			direction: 'sendonly',
			sendEncodings: [
				{ ...SCREEN_ENCODING, scalabilityMode: SCREEN_TIERS } as LayeredEncoding
			]
		});
	} catch {
		return connection.addTransceiver('video', {
			direction: 'sendonly',
			sendEncodings: [{ ...SCREEN_ENCODING }]
		});
	}
}

/**
 * Why screen capture failed: `null` if the person cancelled or refused (`NotAllowedError` or
 * `AbortError`), else the error name only, since messages may hold paths or system text.
 */
export function captureFailure(error: unknown): string | null {
	const name = error instanceof Error ? error.name : 'Error';
	return name === 'NotAllowedError' || name === 'AbortError' ? null : name;
}

/** `getDisplayMedia` constraints: at most full HD at 15 frames a second. */
export const SCREEN_CAPTURE = {
	video: { width: { max: 1920 }, height: { max: 1080 }, frameRate: { max: 15 } },
	audio: false,
	// This page is not offered, to avoid showing the call inside itself.
	selfBrowserSurface: 'exclude',
	surfaceSwitching: 'include',
	systemAudio: 'exclude'
} as const;

/** A screen shown to this member: its track, sender leaf and whether the relay paused it. */
export interface Shown<Track> {
	track: Track;
	/** Leaf of the sender whose frames opened; `null` in a call of two. */
	sender: number | null;
	paused: boolean;
}

/** Group membership as far as the screen needs it. */
interface Seated {
	leaf: number;
	member: number | null;
	name: string;
	own: boolean;
}

/**
 * Whether the screen line may be shown and as whose: only the screen of the server's
 * presenter, and through a relay only if its frames opened under that member's key. Never this
 * member's own.
 */
export function presentationOf<Track>(
	shown: Shown<Track> | null,
	view: {
		presenter: number | null;
		presenting: boolean;
		relay: boolean;
		roster: readonly Seated[];
	}
): { track: Track; name: string; paused: boolean } | null {
	if (!shown || view.presenter === null || view.presenting) return null;
	if (!view.relay) return { track: shown.track, name: '', paused: shown.paused };
	const seat = view.roster.find((one) => one.member === view.presenter);
	if (!seat || seat.own || shown.sender !== seat.leaf) return null;
	return { track: shown.track, name: seat.name, paused: shown.paused };
}

/**
 * Whether sharing `surface` can be previewed without recursion: a window or tab can (this tab
 * is never offered), a whole screen cannot. An unnamed surface counts as a screen.
 */
export function showsNoMirror(surface: string | undefined): boolean {
	return surface === 'window' || surface === 'browser';
}

/** Marks a track for the screen line as detail rather than motion. */
export function asScreen(track: MediaStreamTrack): MediaStreamTrack {
	track.contentHint = 'detail';
	return track;
}

/**
 * Placeholder track for the screen line: an undrawn canvas sends no frames. The line needs a
 * track from the start so that a call of two pairs the lines in order; an end the browser
 * creates for an offer has no transform.
 */
export function idleScreen(): MediaStreamTrack {
	const canvas = document.createElement('canvas');
	canvas.width = 16;
	canvas.height = 16;
	const track = canvas.captureStream(0).getVideoTracks()[0];
	if (!track) throw new Error('the browser made no track of a canvas');
	return track;
}
