// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it, vi } from 'vitest';
import { activeLayers, capFor, FORGET_MS, LAYERS, readTold, Wants, wantsMessage } from './view.ts';

describe('the layer a tile needs', () => {
	it('is the smallest that is three quarters of its height on the screen', () => {
		expect(capFor(170, 1, true)).toBe(1);
		expect(capFor(170, 2, true)).toBe(2);
		expect(capFor(300, 1, true)).toBe(2);
		expect(capFor(500, 1, true)).toBe(3);
		expect(capFor(2000, 2, true)).toBe(3);
	});

	it('is none for a tile that is not on the screen or has no height', () => {
		expect(capFor(500, 1, false)).toBe(0);
		expect(capFor(0, 1, true)).toBe(0);
		expect(capFor(Number.NaN, 1, true)).toBe(0);
	});
});

describe('what the page says', () => {
	it('is the version, the count, each wish kept to the layers, and no screen', () => {
		expect([...wantsMessage([0, 1, 3])]).toEqual([2, 3, 0, 1, 3, 0xff]);
		expect([...wantsMessage([7, -2, 1.9])]).toEqual([2, 3, 3, 0, 1, 0xff]);
	});

	it('names the slot whose screen it wants, one that exists', () => {
		expect([...wantsMessage([3, 3], 1)]).toEqual([2, 2, 3, 3, 1]);
		expect([...wantsMessage([3, 3], 2)]).toEqual([2, 2, 3, 3, 0xff]);
		expect([...wantsMessage([3, 3], -1)]).toEqual([2, 2, 3, 3, 0xff]);
		expect([...wantsMessage([3, 3], 0.5)]).toEqual([2, 2, 3, 3, 0xff]);
	});
});

describe('what the relay says', () => {
	it('is read for what each slot carries and which of our layers are wanted', () => {
		expect(readTold(Uint8Array.from([2, 0b101, 3, 3, 0xff, 0, 1]))).toEqual({
			wanted: 0b101,
			carried: [2, 'paused', 'nothing'],
			screen: 0
		});
		expect(readTold(Uint8Array.from([2, 0, 0, 0xff]))?.screen).toBe('paused');
	});

	it('is nothing when it is not of the shape', () => {
		for (const bad of [
			[],
			[2, 0],
			[2, 0, 0],
			[1, 0, 0, 0],
			[2, 0, 2, 1],
			[2, 0, 1, 4, 0],
			[2, 0, 0, 2],
			[2, 0, 1, 1]
		]) {
			expect(readTold(Uint8Array.from(bad)), bad.join()).toBeNull();
		}
	});
});

describe('our own layers', () => {
	it('the lowest always goes, the others only while somebody wants them', () => {
		expect(activeLayers(0)).toEqual([true, false, false]);
		expect(activeLayers(0b100)).toEqual([true, false, true]);
		expect(activeLayers(0b111)).toEqual([true, true, true]);
		expect(LAYERS.map((l) => l.rid)).toEqual(['l', 'm', 'h']);
	});
});

describe('the wishes of a page', () => {
	it('name the presenter whose screen is wanted, none while the page is hidden, and tell of it', () => {
		const wants = new Wants();
		let heard = 0;
		wants.listen(() => (heard += 1));
		expect(wants.screen).toBeNull();
		wants.present(5);
		wants.present(5);
		expect(wants.screen).toBe(5);
		expect(heard).toBe(1);
		wants.hide(true);
		expect(wants.screen).toBeNull();
		wants.hide(false);
		expect(wants.screen).toBe(5);
		wants.present(null);
		expect(wants.screen).toBeNull();
	});

	it('say all for a sender without a tile and nothing while the page is hidden, and tell of changes', () => {
		const wants = new Wants();
		let heard = 0;
		wants.listen(() => (heard += 1));
		expect(wants.of(4)).toBe(3);
		wants.set(4, 1);
		wants.set(4, 1);
		expect(wants.of(4)).toBe(1);
		wants.hide(true);
		expect([wants.of(4), wants.of(undefined)]).toEqual([0, 0]);
		wants.hide(false);
		expect(heard).toBe(3);
	});

	it('forget a tile only when it stays gone, so that a screen drawn again says nothing', () => {
		vi.useFakeTimers();
		try {
			const wants = new Wants();
			let heard = 0;
			wants.set(4, 1);
			wants.listen(() => (heard += 1));
			wants.forget(4);
			wants.set(4, 1);
			vi.advanceTimersByTime(FORGET_MS * 2);
			expect([wants.of(4), heard]).toEqual([1, 0]);
			wants.forget(4);
			vi.advanceTimersByTime(FORGET_MS);
			expect([wants.of(4), heard]).toEqual([3, 1]);
		} finally {
			vi.useRealTimers();
		}
	});
});
