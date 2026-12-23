// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import {
	clampView,
	MAX_SCALE,
	miniMap,
	panBy,
	stepScale,
	zoomAt,
	type Box,
	type View
} from './zoom.ts';

const box: Box = { width: 1000, height: 600 };
const home: View = { scale: 1, x: 0, y: 0 };

describe('zoom of a shown screen', () => {
	it('goes through fixed steps up and down and stops at the ends', () => {
		expect(stepScale(1, 1)).toBeGreaterThan(1);
		expect(stepScale(MAX_SCALE, 1)).toBe(MAX_SCALE);
		expect(stepScale(1, -1)).toBe(1);
		expect(stepScale(stepScale(1, 1), -1)).toBe(1);
		// A pinched scale between steps moves to the next step.
		expect(stepScale(1.7, 1)).toBeGreaterThan(1.7);
		expect(stepScale(1.7, -1)).toBeLessThan(1.7);
	});

	it('never lets the picture leave the stage: no pan at 100 %, and at most the overhang at more', () => {
		expect(clampView({ scale: 1, x: 300, y: -200 }, box)).toEqual(home);
		expect(clampView({ scale: 2, x: 9999, y: -9999 }, box)).toEqual({
			scale: 2,
			x: 500,
			y: -300
		});
		expect(panBy({ scale: 2, x: 0, y: 0 }, 120, -50, box)).toEqual({
			scale: 2,
			x: 120,
			y: -50
		});
		expect(panBy({ scale: 2, x: 480, y: 0 }, 120, 0, box).x).toBe(500);
	});

	it('keeps the point under the pointer where it is when it zooms there', () => {
		// The pointer is 200 px right and 100 px above the stage centre.
		const before = { scale: 1, x: 0, y: 0 };
		const after = zoomAt(before, 2, { x: 200, y: -100 }, box);
		// screen = scale * point + offset for the point under the pointer.
		expect(2 * 200 + after.x).toBeCloseTo(200);
		expect(2 * -100 + after.y).toBeCloseTo(-100);
		// At 100 % the view is home.
		expect(zoomAt(after, 1, { x: 0, y: 0 }, box)).toEqual(home);
	});

	it('says which part of the picture is on the stage, for the small map', () => {
		expect(miniMap(home)).toEqual({ left: 0, top: 0, width: 1, height: 1 });
		const map = miniMap({ scale: 2, x: 500, y: 300 }, box);
		// Panned fully right and down: the top left quarter of the picture is visible.
		expect(map).toEqual({ left: 0, top: 0, width: 0.5, height: 0.5 });
		expect(miniMap({ scale: 2, x: -500, y: -300 }, box)).toEqual({
			left: 0.5,
			top: 0.5,
			width: 0.5,
			height: 0.5
		});
	});
});
