// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import type { Seat } from '#lib/room/messages.ts';
import { People } from './people.ts';

const seat = (
	leaf: number,
	name: string,
	own = false,
	member: number | null = leaf + 10
): Seat => ({
	leaf,
	own,
	member,
	name,
	secured: true,
	key: new Uint8Array(32)
});

const make = (tracks: string[]) => ({ tracks });

describe('who is on the stage of a call through a relay', () => {
	it('shows each sender under the name the group knows it by, and never ourselves', () => {
		const people = new People<string, { tracks: string[] }>(make);
		const roster = [seat(0, 'Anna', true), seat(1, 'Boris'), seat(2, 'Vera')];
		const list = people.list(
			[
				{ sender: 0, audio: 'echo', video: null, paused: false },
				{ sender: 1, audio: 'a1', video: 'v1', paused: false },
				{ sender: 2, audio: 'a2', video: null, paused: false }
			],
			roster
		);
		expect(list.map((one) => [one.name, one.picture, one.member])).toEqual([
			['Boris', true, 11],
			['Vera', false, 12]
		]);
	});

	it("shows nobody for a leaf the group does not have: a name is the group's, not the relay's", () => {
		const people = new People<string, { tracks: string[] }>(make);
		expect(
			people.list([{ sender: 9, audio: 'a', video: 'v', paused: false }], [seat(1, 'Boris')])
		).toEqual([]);
	});

	it('keeps a stream for as long as its tracks are the same, and makes another when they change', () => {
		const people = new People<string, { tracks: string[] }>(make);
		const roster = [seat(1, 'Boris')];
		const first = people.list([{ sender: 1, audio: 'a', video: 'v', paused: false }], roster)[0]
			.stream;
		const again = people.list([{ sender: 1, audio: 'a', video: 'v', paused: false }], roster)[0]
			.stream;
		expect(again).toBe(first);
		const next = people.list([{ sender: 1, audio: 'a', video: 'w', paused: false }], roster)[0]
			.stream;
		expect(next).not.toBe(first);
		// A returning sender gets a new stream.
		people.list([], roster);
		const back = people.list([{ sender: 1, audio: 'a', video: 'w', paused: false }], roster)[0]
			.stream;
		expect(back).not.toBe(next);
	});

	it('shows the face and says so when the relay paused a picture for want of bandwidth', () => {
		const people = new People<string, { tracks: string[] }>(make);
		const [boris] = people.list(
			[{ sender: 1, audio: 'a', video: 'v', paused: true }],
			[seat(1, 'Boris')]
		);
		expect([boris.picture, boris.paused]).toEqual([false, true]);
	});
});
