// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { follow, levelOf, litBlocks } from './level.ts';

/** A sine of `peak`, 480 samples (10 ms at 48 kHz, whole periods of 1 kHz). */
function sine(peak: number): Float32Array {
	return Float32Array.from(
		{ length: 480 },
		(_, i) => peak * Math.sin((2 * Math.PI * 1000 * i) / 48000)
	);
}

describe('the level of a block of samples', () => {
	it('is none for silence, for no samples and for samples that are not numbers', () => {
		expect(levelOf(new Float32Array(480))).toBe(0);
		expect(levelOf([])).toBe(0);
		expect(levelOf([Number.NaN, Number.POSITIVE_INFINITY])).toBe(0);
	});

	it('is full for full scale and rises with the sound', () => {
		expect(levelOf([1, -1, 1, -1])).toBe(1);
		// RMS of a sine is 0.707 of peak: -3 dB at full scale.
		expect(levelOf(sine(1))).toBeCloseTo(1 - 3.01 / 60, 2);
		expect(levelOf(sine(0.1))).toBeLessThan(levelOf(sine(0.5)));
		expect(levelOf(sine(0.5))).toBeLessThan(levelOf(sine(1)));
	});

	it('puts speech, a sine at 30 dB under full scale, about the middle of the scale', () => {
		const speech = levelOf(sine(Math.SQRT2 * 10 ** (-30 / 20)));
		expect(speech).toBeCloseTo(0.5, 2);
	});

	it('counts a sound under the floor as none, and skips a sample that is not a number', () => {
		expect(levelOf(sine(0.0005))).toBe(0);
		expect(levelOf([0.5, Number.NaN, 0.5])).toBe(levelOf([0.5, 0.5]));
	});
});

describe('the lit blocks', () => {
	it('are none for none and all for full, whole, and held to the row', () => {
		expect(litBlocks(0, 24)).toBe(0);
		expect(litBlocks(1, 24)).toBe(24);
		expect(litBlocks(0.5, 24)).toBe(12);
		expect(litBlocks(2, 24)).toBe(24);
		expect(litBlocks(-1, 24)).toBe(0);
		expect(litBlocks(Number.NaN, 24)).toBe(0);
	});
});

describe('the level that is shown', () => {
	it('rises at once and falls a step at a time, never under none', () => {
		expect(follow(0.2, 0.8)).toBe(0.8);
		expect(follow(0.8, 0.1)).toBeCloseTo(0.75, 10);
		expect(follow(0.02, 0)).toBe(0);
		expect(follow(0.5, 0.5)).toBe(0.5);
	});
});
