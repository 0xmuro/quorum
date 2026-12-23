// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { en } from '#lib/i18n/en.ts';
import { ru } from '#lib/i18n/ru.ts';
import {
	chosenIn,
	deviceName,
	isListed,
	listDevices,
	nextCamera,
	SYSTEM,
	type DeviceInfo
} from './devices.ts';

const info = (kind: DeviceInfo['kind'], deviceId: string, label: string): DeviceInfo => ({
	kind,
	deviceId,
	label
});

const allowed: DeviceInfo[] = [
	info('audioinput', 'default', 'Default - MacBook Pro Microphone'),
	info('audioinput', 'communications', 'Communications - MacBook Pro Microphone'),
	info('audioinput', 'mic-1', 'MacBook Pro Microphone'),
	info('audioinput', 'mic-2', 'AirPods'),
	info('audiooutput', 'default', 'Default - MacBook Pro Speakers'),
	info('audiooutput', 'spk-1', 'MacBook Pro Speakers'),
	info('videoinput', 'cam-1', 'FaceTime HD Camera'),
	info('videoinput', 'cam-2', 'Logitech C920')
];

describe('the lists of devices', () => {
	it('start with "as in the system", carry the name of the device behind it, and hide the browser stand-ins', () => {
		const lists = listDevices(allowed);
		expect(lists.microphones).toEqual([
			{ id: SYSTEM, label: 'MacBook Pro Microphone', position: 0 },
			{ id: 'mic-1', label: 'MacBook Pro Microphone', position: 1 },
			{ id: 'mic-2', label: 'AirPods', position: 2 }
		]);
		expect(lists.speakers.map((device) => device.id)).toEqual([SYSTEM, 'spk-1']);
		expect(lists.named).toBe(true);
	});

	it('give a camera no choice of the system: its own are all there is', () => {
		expect(listDevices(allowed).cameras.map((device) => device.id)).toEqual(['cam-1', 'cam-2']);
	});

	it('name nobody before the browser allows it, and keep only what can be chosen', () => {
		// Before permission Chrome lists one device per kind without id or name.
		const lists = listDevices([
			info('audioinput', '', ''),
			info('videoinput', '', ''),
			info('audiooutput', '', '')
		]);
		expect(lists).toEqual({
			microphones: [{ id: SYSTEM, label: '', position: 0 }],
			cameras: [],
			speakers: [{ id: SYSTEM, label: '', position: 0 }],
			named: false
		});
	});

	it('number a device with no name by its place, and list one device once', () => {
		const lists = listDevices([
			info('videoinput', 'a', ''),
			info('videoinput', 'a', 'Same again'),
			info('videoinput', 'b', '  ')
		]);
		expect(lists.cameras).toEqual([
			{ id: 'a', label: '', position: 1 },
			{ id: 'b', label: '', position: 2 }
		]);
	});

	it('are empty where the browser lists nothing', () => {
		expect(listDevices([])).toEqual({
			microphones: [],
			cameras: [],
			speakers: [],
			named: false
		});
	});
});

describe('the name of a device, in the language that is spoken', () => {
	const { microphones, cameras } = listDevices(allowed);
	const unnamed = listDevices([info('videoinput', 'a', ''), info('videoinput', 'b', '')]).cameras;

	it('is the name the browser gave, whichever the language', () => {
		expect(deviceName(microphones[2], 'microphone', ru.devices)).toBe('AirPods');
		expect(deviceName(cameras[0], 'camera', en.devices)).toBe('FaceTime HD Camera');
	});

	it('is the system’s choice named in the words of the language, with the device behind it', () => {
		expect(deviceName(microphones[0], 'microphone', ru.devices)).toBe(
			'Как в системе (MacBook Pro Microphone)'
		);
		expect(deviceName(microphones[0], 'microphone', en.devices)).toBe(
			'System default (MacBook Pro Microphone)'
		);
		expect(deviceName({ id: SYSTEM, label: '', position: 0 }, 'speaker', en.devices)).toBe(
			'System default'
		);
		expect(deviceName({ id: SYSTEM, label: '', position: 0 }, 'speaker', ru.devices)).toBe(
			'Как в системе'
		);
	});

	it('is the kind and the place for a device that gave no name, in each language', () => {
		expect(unnamed.map((device) => deviceName(device, 'camera', ru.devices))).toEqual([
			'Камера 1',
			'Камера 2'
		]);
		expect(unnamed.map((device) => deviceName(device, 'camera', en.devices))).toEqual([
			'Camera 1',
			'Camera 2'
		]);
	});
});

describe('the device that stands chosen', () => {
	const { microphones, cameras } = listDevices(allowed);

	it('is the one asked for while it is listed, and the first of the list once it is gone', () => {
		expect(isListed(microphones, 'mic-2')).toBe(true);
		expect(chosenIn(microphones, 'mic-2')).toBe('mic-2');
		expect(chosenIn(microphones, 'unplugged')).toBe(SYSTEM);
		expect(chosenIn(cameras, 'unplugged')).toBe('cam-1');
		expect(chosenIn([], 'anything')).toBe(SYSTEM);
	});

	it('turns to the next camera, round the list, and to none with fewer than two', () => {
		expect(nextCamera(cameras, 'cam-1')).toBe('cam-2');
		expect(nextCamera(cameras, 'cam-2')).toBe('cam-1');
		// An unlisted camera counts as before the first.
		expect(nextCamera(cameras, 'gone')).toBe('cam-1');
		expect(nextCamera(cameras.slice(0, 1), 'cam-1')).toBeNull();
		expect(nextCamera([], 'cam-1')).toBeNull();
	});
});
