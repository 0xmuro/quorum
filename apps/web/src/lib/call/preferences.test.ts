// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import {
	clampVolume,
	defaults,
	keepPreferences,
	loadPreferences,
	readPreferences,
	type Preferences
} from './preferences.ts';

function storage(initial?: string) {
	const kept = new Map<string, string>();
	if (initial !== undefined) kept.set('quorum.devices', initial);
	return {
		getItem: (key: string) => kept.get(key) ?? null,
		setItem: (key: string, value: string) => void kept.set(key, value),
		raw: () => kept.get('quorum.devices')
	};
}

describe('the choices about devices', () => {
	it('are the defaults until made, then kept and read back as they were', () => {
		const browser = storage();
		expect(loadPreferences(browser)).toEqual(defaults);
		const chosen: Preferences = {
			microphone: 'mic-2',
			camera: 'cam-2',
			speaker: 'spk-1',
			noise: false,
			echo: true,
			gain: false,
			volume: 35,
			seeSelf: false,
			joinMicOff: true,
			joinCameraOff: true
		};
		keepPreferences(chosen, browser);
		expect(loadPreferences(browser)).toEqual(chosen);
	});

	it('take the default for each field that is not as it should be, and keep the others', () => {
		const damaged = {
			microphone: 7,
			camera: 'x'.repeat(300),
			speaker: 'spk-1',
			noise: 'yes',
			echo: false,
			volume: 'loud',
			seeSelf: null,
			joinMicOff: true
		};
		expect(readPreferences(damaged)).toEqual({
			...defaults,
			speaker: 'spk-1',
			echo: false,
			joinMicOff: true
		});
	});

	it('hold the volume to 0 to 100, whole, and the default for what is no number', () => {
		expect(readPreferences({ volume: 250 }).volume).toBe(100);
		expect(readPreferences({ volume: -4 }).volume).toBe(0);
		expect(readPreferences({ volume: 33.6 }).volume).toBe(34);
		expect(clampVolume(Number.NaN)).toBe(defaults.volume);
		expect(clampVolume(Number.POSITIVE_INFINITY)).toBe(defaults.volume);
	});

	it('are the defaults where what is kept is not even JSON, or not an object', () => {
		expect(loadPreferences(storage('{not json'))).toEqual(defaults);
		expect(loadPreferences(storage('7'))).toEqual(defaults);
		expect(loadPreferences(storage('null'))).toEqual(defaults);
		expect(loadPreferences(storage('["a"]'))).toEqual(defaults);
	});

	it('do not read a field that only an inherited property could supply', () => {
		const inherited = Object.create({ microphone: 'planted', volume: 1 }) as unknown;
		expect(readPreferences(inherited)).toEqual(defaults);
	});

	it('are the defaults, without a complaint, where the browser keeps nothing', () => {
		const denied = () => {
			throw new Error('denied');
		};
		const closed = { getItem: denied, setItem: denied };
		expect(loadPreferences(closed)).toEqual(defaults);
		expect(() => keepPreferences(defaults, closed)).not.toThrow();
	});

	it('keep a copy: changing what was read does not change the defaults', () => {
		const read = loadPreferences(storage());
		read.volume = 1;
		expect(loadPreferences(storage()).volume).toBe(80);
		expect(defaults.volume).toBe(80);
	});
});
