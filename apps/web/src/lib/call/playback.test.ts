// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { Playback } from './playback.ts';

describe('what may be played', () => {
	it('is nothing until the worker has opened a frame of the kind', () => {
		const playback = new Playback<string>();
		playback.arrived('audio', 'sound');
		playback.arrived('video', 'picture');
		expect(playback.playable).toEqual([]);
		playback.opened('video');
		expect(playback.playable).toEqual(['picture']);
		playback.opened('audio');
		expect(playback.playable).toEqual(['sound', 'picture']);
	});

	it('may be proved before the track is there', () => {
		const playback = new Playback<string>();
		playback.opened('audio');
		expect(playback.playable).toEqual([]);
		playback.arrived('audio', 'sound');
		expect(playback.playable).toEqual(['sound']);
	});
});
