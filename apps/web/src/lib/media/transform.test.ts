// SPDX-License-Identifier: AGPL-3.0-only

// The media path through the real WebAssembly module with keys two members agreed.

import { beforeAll, describe, expect, it } from 'vitest';
import { loadCoreForTests } from '#lib/core/testing.ts';
import { Invitation } from '#lib/core/pkg/quorum.js';
import { Media, RoomMember } from '#lib/core/room-pkg/quorum_room.js';
import { CallHost } from '#lib/call/host.ts';
import { fakeClock, fakeService, localRooms, settle } from '#lib/room/testing.ts';
import { transformFrame, type EncodedFrame } from './transform.ts';

let memory: WebAssembly.Memory;
/** Two members of one room and its invitation. */
let alice: RoomMember;
let bob: RoomMember;
let fragment: string;

beforeAll(async () => {
	loadCoreForTests();
	const made = Invitation.fromRandom(new Uint8Array(48).fill(5));
	fragment = made.fragment();
	const service = fakeService();
	const sides = [0, 1].map(() => {
		const time = fakeClock();
		const rooms = localRooms(() => fragment, time.clock);
		const host = new CallHost({
			control: service.control,
			rooms: rooms.rooms,
			peers: {
				open: () => ({
					offer: () => Promise.resolve(),
					apply: () => Promise.resolve(),
					add: () => Promise.resolve(),
					picture: () => Promise.resolve(),
					sound: () => Promise.resolve(),
					screen: () => Promise.resolve(),
					keyFrames: () => Promise.resolve(0),
					close: () => undefined
				})
			},
			clock: time.clock,
			changed: () => undefined
		});
		return { host, rooms };
	});
	for (const side of sides) {
		side.host.join(made.room());
		await settle();
	}
	const [first, second] = sides;
	if (!first || !second) throw new Error('two sides');
	alice = first.rooms.latest();
	bob = second.rooms.latest();
	memory = first.rooms.memory;
});

/** A recognisable VP8 inter frame. */
function videoFrame(length: number): Uint8Array {
	const frame = new Uint8Array(length);
	for (let i = 0; i < length; i += 1) frame[i] = i % 251;
	frame[0] = 0x51;
	return frame;
}

function through(
	member: RoomMember,
	side: 'send' | 'receive',
	media: Media,
	bytes: Uint8Array
): Uint8Array | null {
	const frame: EncodedFrame = { data: bytes.slice().buffer };
	return transformFrame(member, memory, side, media, frame, 1)
		? new Uint8Array(frame.data)
		: null;
}

describe('a frame through the worker', () => {
	it('is sealed by one side and opened by the other', () => {
		for (const length of [3, 100, 70_000]) {
			const plain = videoFrame(length);
			const sealed = through(alice, 'send', Media.Vp8, plain);
			expect(sealed).not.toBeNull();
			expect(sealed!.length).toBeGreaterThan(plain.length + 16);
			expect(sealed!.slice(0, 1)).toEqual(plain.slice(0, 1));
			expect(through(bob, 'receive', Media.Vp8, sealed!)).toEqual(plain);
		}
	});

	it('gives sound one size, whatever the browser made of it', () => {
		// Firefox silence and a tone, both one 20 ms frame (RFC 6716).
		const silence = new Uint8Array([0xf8, 0xff, 0xfe]);
		const tone = new Uint8Array(81).fill(7);
		tone[0] = 0xf8;
		const sealed = [silence, tone].map((packet) => through(alice, 'send', Media.Opus, packet)!);
		expect(sealed[0].length).toBe(sealed[1].length);
		expect(sealed[0].length).toBeGreaterThan(160 + 16);
		// Arrives with Opus padding, which decoders skip.
		const heard = through(bob, 'receive', Media.Opus, sealed[0])!;
		expect(heard.length).toBe(160);
		expect([...heard.slice(0, 5)]).toEqual([0xfb, 0x41, 155, 0xff, 0xfe]);
		expect(heard.slice(5).every((byte) => byte === 0)).toBe(true);
		expect(through(bob, 'receive', Media.Opus, sealed[1])!.length).toBe(160);
		// A non-Opus packet is not sent.
		expect(through(alice, 'send', Media.Opus, new Uint8Array(0))).toBeNull();
	});

	it('goes nowhere without a key, and is left as it was', () => {
		// Has the link, in no group.
		const outside = new RoomMember(fragment, 0x0004, new Uint8Array(32), '');
		const plain = videoFrame(50);
		const frame: EncodedFrame = { data: plain.slice().buffer };
		expect(transformFrame(outside, memory, 'send', Media.Vp8, frame, 1)).toBe(false);
		expect(new Uint8Array(frame.data)).toEqual(plain);
		const sealed = through(alice, 'send', Media.Vp8, plain)!;
		expect(through(outside, 'receive', Media.Vp8, sealed)).toBeNull();
		expect(outside.lackedKey()).toBe(true);
		outside.free();
	});

	it('is not played when it was changed, replayed or never sealed', () => {
		const sealed = through(alice, 'send', Media.Vp8, videoFrame(80))!;
		const changed = sealed.slice();
		changed[changed.length - 1] ^= 1;
		expect(through(bob, 'receive', Media.Vp8, changed)).toBeNull();
		// Altered and replayed frames have their key, so no key frame is requested.
		expect(bob.lackedKey()).toBe(false);
		expect(through(bob, 'receive', Media.Vp8, videoFrame(80))).toBeNull();
		expect(through(bob, 'receive', Media.Vp8, sealed)).not.toBeNull();
		expect(through(bob, 'receive', Media.Vp8, sealed)).toBeNull();
		expect(bob.lackedKey()).toBe(false);
	});

	it('survives the module growing its memory', () => {
		through(alice, 'send', Media.Vp8, videoFrame(100));
		const large = videoFrame(3_000_000);
		const sealed = through(alice, 'send', Media.Vp8, large)!;
		expect(through(bob, 'receive', Media.Vp8, sealed)).toEqual(large);
	});

	it('is refused when larger than a frame of a call', () => {
		expect(through(alice, 'send', Media.Vp8, videoFrame(4 * 1024 * 1024 + 1))).toBeNull();
	});
});
