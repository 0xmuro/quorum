// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import {
	addScreenLine,
	captureFailure,
	ASK_FOR_TIERS,
	type LayeredEncoding,
	presentationOf,
	SCREEN_TIERS,
	showsNoMirror
} from './share.ts';

const roster = [
	{ leaf: 0, member: 1, name: 'Anna', own: true },
	{ leaf: 2, member: 4, name: 'Boris', own: false },
	{ leaf: 3, member: 7, name: 'Vera', own: false }
];
const group = { presenter: 4, presenting: false, relay: true, roster };
const screen = (sender: number | null, paused = false) => ({ track: 'T', sender, paused });

describe('what of a screen line is shown', () => {
	it('is the screen of the member the server says presents, by the key its frames opened under', () => {
		expect(presentationOf(screen(2), group)).toEqual({
			track: 'T',
			name: 'Boris',
			paused: false
		});
		expect(presentationOf(screen(2, true), group)?.paused).toBe(true);
	});

	it('is nothing when the frames name another member than the presenter: a relay cannot swap it', () => {
		expect(presentationOf(screen(3), group)).toBeNull();
		expect(presentationOf(screen(null), group)).toBeNull();
	});

	it('is nothing while nobody presents, while we do, or for our own seat', () => {
		expect(presentationOf(screen(2), { ...group, presenter: null })).toBeNull();
		expect(presentationOf(screen(2), { ...group, presenting: true })).toBeNull();
		expect(presentationOf(screen(0), { ...group, presenter: 1 })).toBeNull();
		expect(presentationOf(screen(2), { ...group, presenter: 9 })).toBeNull();
		expect(presentationOf(null, group)).toBeNull();
	});

	it("in a call of two is the other member's, once the server says it presents", () => {
		const pair = { presenter: 4, presenting: false, relay: false, roster: [] };
		expect(presentationOf(screen(null), pair)).toEqual({ track: 'T', name: '', paused: false });
		expect(presentationOf(screen(null), { ...pair, presenter: null })).toBeNull();
	});
});

describe('what of our own screen may be shown back to us', () => {
	it('shows a window and a tab, which cannot hold this page', () => {
		expect(showsNoMirror('window')).toBe(true);
		expect(showsNoMirror('browser')).toBe(true);
	});

	it('does not show a whole screen, nor what the browser does not name', () => {
		expect(showsNoMirror('monitor')).toBe(false);
		expect(showsNoMirror(undefined)).toBe(false);
	});
});

describe('the line a screen is sent on through a relay', () => {
	const line = { sender: 'S' };
	const first = (init: RTCRtpTransceiverInit | undefined): LayeredEncoding | undefined =>
		init?.sendEncodings?.[0];
	it('asks for three temporal layers, so that the relay can take the upper ones from a narrow line', () => {
		const asked: RTCRtpTransceiverInit[] = [];
		const connection = {
			addTransceiver: (_kind: string, init: RTCRtpTransceiverInit) => (asked.push(init), line)
		} as unknown as RTCPeerConnection;
		expect(addScreenLine(connection, true)).toBe(line);
		expect(asked).toHaveLength(1);
		expect(first(asked[0])?.scalabilityMode).toBe(SCREEN_TIERS);
		expect(asked[0]?.direction).toBe('sendonly');
	});

	it('asks for one layer for now (see ASK_FOR_TIERS)', () => {
		const asked: RTCRtpTransceiverInit[] = [];
		const connection = {
			addTransceiver: (_kind: string, init: RTCRtpTransceiverInit) => (asked.push(init), line)
		} as unknown as RTCPeerConnection;
		expect(ASK_FOR_TIERS).toBe(false);
		addScreenLine(connection);
		expect(first(asked[0])?.scalabilityMode).toBeUndefined();
		expect(first(asked[0])?.maxBitrate).toBe(2_500_000);
	});

	it('falls back to one layer in a browser that refuses them, with the rest of the encoding as it was', () => {
		const asked: RTCRtpTransceiverInit[] = [];
		const connection = {
			addTransceiver: (_kind: string, init: RTCRtpTransceiverInit) => {
				asked.push(init);
				if (first(init)?.scalabilityMode) throw new DOMException('no', 'OperationError');
				return line;
			}
		} as unknown as RTCPeerConnection;
		expect(addScreenLine(connection, true)).toBe(line);
		expect(asked).toHaveLength(2);
		expect(first(asked[1])?.scalabilityMode).toBeUndefined();
		expect(first(asked[1])?.maxBitrate).toBe(2_500_000);
	});
});

describe('what the person is told when the screen did not come', () => {
	const named = (name: string) => new DOMException('x', name);

	it('is nothing when the person chose nothing or said no: that is an answer', () => {
		expect(captureFailure(named('NotAllowedError'))).toBeNull();
		expect(captureFailure(named('AbortError'))).toBeNull();
	});

	it('is the name of the error when the browser or the system could not give the screen', () => {
		// A portal or source failure must not look like a dead button.
		expect(captureFailure(named('NotReadableError'))).toBe('NotReadableError');
		expect(captureFailure(named('NotFoundError'))).toBe('NotFoundError');
		expect(captureFailure(new TypeError('x'))).toBe('TypeError');
	});

	it('does not carry what the error says, only its name', () => {
		expect(captureFailure(new DOMException('secret words', 'NotReadableError'))).toBe(
			'NotReadableError'
		);
		expect(captureFailure('a string')).toBe('Error');
	});
});
