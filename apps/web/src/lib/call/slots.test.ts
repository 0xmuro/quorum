// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { Slots } from './slots.ts';

describe('what of the others may be played through a relay', () => {
	it('plays nothing before the worker has opened a frame of it', () => {
		const slots = new Slots<string>();
		slots.arrived(0, 'audio', 'a0');
		slots.arrived(0, 'video', 'v0');
		expect(slots.tiles()).toEqual([]);
		slots.opened(0, 'video', 3);
		expect(slots.tiles()).toEqual([{ sender: 3, audio: null, video: 'v0', paused: false }]);
	});

	it('groups what one sender sent into one tile, wherever the relay put it', () => {
		const slots = new Slots<string>();
		slots.arrived(0, 'audio', 'a0');
		slots.arrived(1, 'video', 'v1');
		slots.opened(0, 'audio', 4);
		slots.opened(1, 'video', 4);
		expect(slots.tiles()).toEqual([{ sender: 4, audio: 'a0', video: 'v1', paused: false }]);
	});

	it('does not put one sender onto another: sound from one slot and picture from a slot of another are two tiles', () => {
		const slots = new Slots<string>();
		for (const slot of [0, 1]) {
			slots.arrived(slot, 'audio', `a${slot}`);
			slots.arrived(slot, 'video', `v${slot}`);
		}
		slots.opened(0, 'audio', 2);
		slots.opened(0, 'video', 5);
		slots.opened(1, 'audio', 5);
		slots.opened(1, 'video', 2);
		expect(slots.tiles()).toEqual([
			{ sender: 2, audio: 'a0', video: 'v1', paused: false },
			{ sender: 5, audio: 'a1', video: 'v0', paused: false }
		]);
	});

	it('follows a slot to its next sender and lists the tiles by sender', () => {
		const slots = new Slots<string>();
		slots.arrived(0, 'video', 'v0');
		slots.arrived(1, 'video', 'v1');
		slots.opened(0, 'video', 7);
		slots.opened(1, 'video', 1);
		expect(slots.tiles().map((tile) => tile.sender)).toEqual([1, 7]);
		// Another sender takes slot 0: the old tile is gone.
		slots.opened(0, 'video', 3);
		expect(slots.tiles().map((tile) => tile.sender)).toEqual([1, 3]);
	});

	it('shows no tile for a frame that opened on a line that has no track', () => {
		const slots = new Slots<string>();
		slots.opened(2, 'audio', 9);
		expect(slots.tiles()).toEqual([]);
	});

	it('marks the tile of a slot the relay paused, and knows the sender a slot last carried', () => {
		const slots = new Slots<string>();
		slots.arrived(0, 'audio', 'a0');
		slots.arrived(0, 'video', 'v0');
		slots.opened(0, 'audio', 6);
		expect(slots.senderIn(0)).toBe(6);
		expect(slots.senderIn(1)).toBeUndefined();
		slots.paused(0, true);
		expect(slots.tiles()).toEqual([{ sender: 6, audio: 'a0', video: null, paused: true }]);
		slots.paused(0, false);
		expect(slots.tiles()[0].paused).toBe(false);
	});
});
