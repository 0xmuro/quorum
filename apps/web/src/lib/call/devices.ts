// SPDX-License-Identifier: AGPL-3.0-only

// Devices as the settings show them: the browser's list, ordered and named for people. It neither
// requests nor holds a device (session.svelte.ts does).

export type DeviceKind = 'microphone' | 'camera' | 'speaker';

/** Part of `MediaDeviceInfo`. */
export interface DeviceInfo {
	deviceId: string;
	kind: MediaDeviceKind;
	label: string;
}

export interface Device {
	id: string;
	/** Browser's name or empty; for the system choice, the device behind it. */
	label: string;
	/** Position from 1, used to name unnamed devices ("Camera 2"). */
	position: number;
}

/** Words of a language for device names. */
export interface DeviceWords {
	system: (name: string) => string;
	names: Record<DeviceKind, string>;
}

/** Display name of a device in the language of `words`. */
export function deviceName(device: Device, kind: DeviceKind, words: DeviceWords): string {
	if (device.id === SYSTEM) return words.system(device.label);
	return device.label || `${words.names[kind]} ${device.position}`;
}

export interface DeviceLists {
	microphones: Device[];
	cameras: Device[];
	speakers: Device[];
	/** Names are available only after access is allowed. */
	named: boolean;
}

/** Id of the system default. */
export const SYSTEM = '';

export const noDevices: DeviceLists = { microphones: [], cameras: [], speakers: [], named: false };

/** Chrome's two stand-ins for the system choice. */
const STAND_INS = new Set(['default', 'communications']);

const kinds: Record<DeviceKind, MediaDeviceKind> = {
	microphone: 'audioinput',
	camera: 'videoinput',
	speaker: 'audiooutput'
};

/** Name of the system choice without the browser's "Default - " prefix. */
function systemName(infos: DeviceInfo[]): string {
	const standing = infos.find((info) => info.deviceId === 'default');
	// The browser adds "Default - " in its interface language.
	return standing?.label.replace(/^(default|по умолчанию)\s*[-–—]\s*/i, '').trim() ?? ''; // i18n-exempt
}

function listOf(infos: DeviceInfo[], kind: DeviceKind): Device[] {
	const ofKind = infos.filter((info) => info.kind === kinds[kind]);
	const seen = new Set<string>();
	const real: Device[] = [];
	for (const info of ofKind) {
		if (info.deviceId === '' || STAND_INS.has(info.deviceId) || seen.has(info.deviceId))
			continue;
		seen.add(info.deviceId);
		real.push({ id: info.deviceId, label: info.label.trim(), position: real.length + 1 });
	}
	// Cameras have no system default; the first listed is the browser's.
	if (kind === 'camera') return real;
	if (ofKind.length === 0) return [];
	return [{ id: SYSTEM, label: systemName(ofKind), position: 0 }, ...real];
}

export function listDevices(infos: DeviceInfo[]): DeviceLists {
	return {
		microphones: listOf(infos, 'microphone'),
		cameras: listOf(infos, 'camera'),
		speakers: listOf(infos, 'speaker'),
		named: infos.some((info) => info.label.trim() !== '')
	};
}

export function isListed(list: Device[], id: string): boolean {
	return list.some((device) => device.id === id);
}

/** The requested id if still present, else the system's. */
export function chosenIn(list: Device[], id: string): string {
	return isListed(list, id) ? id : (list[0]?.id ?? SYSTEM);
}

/** The next camera, or `null` with fewer than two. */
export function nextCamera(list: Device[], id: string): string | null {
	if (list.length < 2) return null;
	const at = list.findIndex((device) => device.id === id);
	return list[(at + 1) % list.length]?.id ?? null;
}
