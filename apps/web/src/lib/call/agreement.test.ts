// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import {
	preferred,
	requireAgreed,
	requireAgreedRelay,
	requireGuarded,
	requireGuardedRelay,
	type RelayTransceiver,
	type Transceiver
} from './agreement.ts';

/** Shortened Chrome 158 capabilities. */
const AUDIO = ['audio/opus', 'audio/red', 'audio/G722', 'audio/PCMU', 'audio/telephone-event'];
const VIDEO = ['video/H264', 'video/VP8', 'video/rtx', 'video/red', 'video/ulpfec'];
const codecs = (types: string[]) => types.map((mimeType) => ({ mimeType }));
const types = (found: { mimeType: string }[]) => found.map((c) => c.mimeType);

function transceiver(kind: string, agreed: string[], guards: [unknown, unknown] = [{}, {}]) {
	return {
		sender: { transform: guards[0], getParameters: () => ({ codecs: codecs(agreed) }) },
		receiver: { transform: guards[1], track: { kind } }
	} satisfies Transceiver;
}

const sound = () => transceiver('audio', ['audio/opus']);
const picture = () => transceiver('video', ['video/VP8', 'video/rtx']);

describe('what a connection may negotiate', () => {
	it('offers only what passes through a transform', () => {
		expect(types(preferred('audio', codecs(AUDIO)))).toEqual(['audio/opus']);
		expect(types(preferred('video', codecs(VIDEO)))).toEqual(['video/VP8', 'video/rtx']);
		expect(() => preferred('video', codecs(['video/H264', 'video/rtx']))).toThrow();
		expect(() => preferred('audio', [])).toThrow();
	});

	it('accepts the agreement it asked for', () => {
		expect(() => requireAgreed([sound(), picture()])).not.toThrow();
	});

	it('refuses tones, another format or none', () => {
		for (const [kind, agreed] of [
			['audio', ['audio/opus', 'audio/telephone-event']],
			['audio', ['audio/PCMU']],
			['audio', []],
			['video', ['video/H264', 'video/rtx']],
			['video', ['video/rtx']],
			['video', ['video/VP8', 'video/red']],
			['text', ['audio/opus']]
		] as const) {
			expect(() => requireAgreed([transceiver(kind, [...agreed])]), agreed.join()).toThrow();
		}
	});
});

describe('what a connection must look like', () => {
	it('is one sound and two videos, the picture and the screen, with a transform at every end', () => {
		expect(() => requireGuarded([picture(), sound(), picture()])).not.toThrow();
	});

	it('is refused with an end left open', () => {
		for (const guards of [
			[null, {}],
			[{}, null],
			[{}, undefined]
		] as [unknown, unknown][]) {
			const open = transceiver('video', ['video/VP8'], guards);
			expect(() => requireGuarded([sound(), picture(), open])).toThrow('transform');
			expect(() => requireGuarded([sound(), open, picture()])).toThrow('transform');
		}
	});

	it('is refused with a stream more, less or twice', () => {
		for (const streams of [
			[sound()],
			[sound(), sound()],
			[sound(), picture()],
			[sound(), picture(), picture(), picture()],
			[sound(), sound(), picture()],
			[]
		]) {
			expect(() => requireGuarded(streams)).toThrow('not one');
		}
	});
});

/** A relay connection line: sending, or a receiving slot. */
function line(
	kind: string,
	direction: 'sendonly' | 'recvonly',
	transform: unknown = {},
	agreed: string[] = kind === 'audio' ? ['audio/opus'] : ['video/VP8', 'video/rtx']
) {
	return {
		direction,
		sender: {
			transform: direction === 'sendonly' ? transform : null,
			getParameters: () => ({ codecs: codecs(direction === 'sendonly' ? agreed : []) })
		},
		receiver: {
			transform: direction === 'recvonly' ? transform : null,
			track: { kind },
			getParameters: () => ({ codecs: codecs(direction === 'recvonly' ? agreed : []) })
		}
	} satisfies RelayTransceiver;
}

function toTheRelay(slots: number, screen = false): RelayTransceiver[] {
	const lines = [line('audio', 'sendonly'), line('video', 'sendonly')];
	if (screen) lines.push(line('video', 'sendonly'));
	for (let at = 0; at < slots; at += 1) {
		lines.push(line('audio', 'recvonly'), line('video', 'recvonly'));
	}
	if (screen) lines.push(line('video', 'recvonly'));
	return lines;
}

describe('a connection to a relay', () => {
	it('is one sound and one video that send and a slot of each for the others, every used end with a transform', () => {
		expect(() => requireGuardedRelay(toTheRelay(7), 7)).not.toThrow();
		expect(() => requireGuardedRelay(toTheRelay(2), 2)).not.toThrow();
	});

	it('with a screen has one more line of video each way', () => {
		expect(() => requireGuardedRelay(toTheRelay(7, true), 7, true)).not.toThrow();
		expect(() => requireGuardedRelay(toTheRelay(7, true), 7)).toThrow();
		expect(() => requireGuardedRelay(toTheRelay(7), 7, true)).toThrow();
		const open = toTheRelay(7, true);
		open[2] = line('video', 'sendonly', null);
		expect(() => requireGuardedRelay(open, 7, true), 'the screen sent bare').toThrow(
			'transform'
		);
		const blind = toTheRelay(7, true);
		blind[blind.length - 1] = line('video', 'recvonly', null);
		expect(() => requireGuardedRelay(blind, 7, true), 'the screen received bare').toThrow(
			'transform'
		);
	});

	it('is refused with another number of slots, a second line that sends, or a line of no direction', () => {
		expect(() => requireGuardedRelay(toTheRelay(6), 7)).toThrow();
		expect(() => requireGuardedRelay(toTheRelay(8), 7)).toThrow();
		expect(() =>
			requireGuardedRelay([...toTheRelay(7), line('audio', 'sendonly')], 7)
		).toThrow();
		expect(() =>
			requireGuardedRelay(
				[...toTheRelay(7), { ...line('audio', 'recvonly'), direction: 'sendrecv' }],
				7
			)
		).toThrow();
	});

	it('is refused with any end that is used left without a transform', () => {
		for (const at of [0, 1, 2, 9, 15]) {
			const lines = toTheRelay(7);
			const open = lines[at];
			lines[at] = line(
				open.receiver.track.kind,
				open.direction === 'sendonly' ? 'sendonly' : 'recvonly',
				null
			);
			expect(() => requireGuardedRelay(lines, 7), `line ${at}`).toThrow();
		}
	});

	it('accepts what it asked for and refuses tones or another format on any line', () => {
		expect(() => requireAgreedRelay(toTheRelay(7))).not.toThrow();
		const tones = toTheRelay(7);
		tones[0] = line('audio', 'sendonly', {}, ['audio/opus', 'audio/telephone-event']);
		expect(() => requireAgreedRelay(tones)).toThrow();
		const other = toTheRelay(7);
		other[5] = line('video', 'recvonly', {}, ['video/H264']);
		expect(() => requireAgreedRelay(other)).toThrow();
		// A sending line that agreed nothing is no agreement.
		const none = toTheRelay(7);
		none[1] = line('video', 'sendonly', {}, []);
		expect(() => requireAgreedRelay(none)).toThrow();
	});
});
