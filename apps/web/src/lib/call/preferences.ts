// SPDX-License-Identifier: AGPL-3.0-only

// Device preferences for all rooms: devices, audio processing, volume and what is off on joining.
// Device ids are the browser's, per site; nothing secret or room-specific.
//
// Stored data is untrusted: each field is validated separately and an invalid one takes its
// default.

type Kept = Pick<Storage, 'getItem' | 'setItem'>;

export interface Preferences {
	/** Device id; empty for the system default. */
	microphone: string;
	camera: string;
	speaker: string;
	noise: boolean;
	echo: boolean;
	gain: boolean;
	/** 0 to 100. */
	volume: number;
	/** Whether the self view is shown. */
	seeSelf: boolean;
	joinMicOff: boolean;
	joinCameraOff: boolean;
}

export const defaults: Readonly<Preferences> = {
	microphone: '',
	camera: '',
	speaker: '',
	noise: true,
	echo: true,
	gain: true,
	volume: 80,
	seeSelf: true,
	joinMicOff: false,
	joinCameraOff: false
};

const KEY = 'quorum.devices';
const ID_LIMIT = 256;

function field(data: object, key: keyof Preferences): unknown {
	return Object.getOwnPropertyDescriptor(data, key)?.value;
}

function text(data: object, key: 'microphone' | 'camera' | 'speaker'): string {
	const value = field(data, key);
	return typeof value === 'string' && value.length <= ID_LIMIT ? value : defaults[key];
}

function flag(
	data: object,
	key: 'noise' | 'echo' | 'gain' | 'seeSelf' | 'joinMicOff' | 'joinCameraOff'
): boolean {
	const value = field(data, key);
	return typeof value === 'boolean' ? value : defaults[key];
}

export function clampVolume(volume: number): number {
	return Number.isFinite(volume)
		? Math.min(100, Math.max(0, Math.round(volume)))
		: defaults.volume;
}

/** Validates stored or foreign data into preferences. */
export function readPreferences(data: unknown): Preferences {
	if (typeof data !== 'object' || data === null) return { ...defaults };
	const volume = field(data, 'volume');
	return {
		microphone: text(data, 'microphone'),
		camera: text(data, 'camera'),
		speaker: text(data, 'speaker'),
		noise: flag(data, 'noise'),
		echo: flag(data, 'echo'),
		gain: flag(data, 'gain'),
		volume: typeof volume === 'number' ? clampVolume(volume) : defaults.volume,
		seeSelf: flag(data, 'seeSelf'),
		joinMicOff: flag(data, 'joinMicOff'),
		joinCameraOff: flag(data, 'joinCameraOff')
	};
}

export function loadPreferences(storage?: Kept): Preferences {
	try {
		const raw = (storage ?? localStorage).getItem(KEY);
		return raw === null ? { ...defaults } : readPreferences(JSON.parse(raw));
	} catch {
		return { ...defaults };
	}
}

export function keepPreferences(preferences: Preferences, storage?: Kept): void {
	try {
		(storage ?? localStorage).setItem(KEY, JSON.stringify(preferences));
	} catch {
		// Without storage, choices end with the page.
	}
}
