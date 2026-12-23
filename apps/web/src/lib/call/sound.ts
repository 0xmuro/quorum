// SPDX-License-Identifier: AGPL-3.0-only

// Sound handling of the settings: microphone level, a speaker test tone and a microphone test that
// records and plays back. Nothing leaves the device and recordings stay in memory. The page's
// policy forbids `blob:`, so playback goes through the audio graph. Needs a browser; the math is in
// level.ts.

import { follow, levelOf } from './level.ts';
import { clampVolume } from './preferences.ts';

interface Sinkable {
	setSinkId(id: string): Promise<void>;
}

function sinkable(thing: object): thing is Sinkable {
	return 'setSinkId' in thing && typeof thing.setSinkId === 'function';
}

/** Whether the browser can choose an output speaker. */
export function supportsSpeakerChoice(): boolean {
	return typeof HTMLMediaElement !== 'undefined' && 'setSinkId' in HTMLMediaElement.prototype;
}

/** Whether the browser can record and play back. */
export function supportsRecording(): boolean {
	return typeof MediaRecorder !== 'undefined' && typeof AudioContext !== 'undefined';
}

/**
 * Speaker and volume for the other member's audio. A missing speaker leaves the output
 * unchanged.
 */
export function listening(volume: number, speaker: string) {
	return (element: HTMLMediaElement) => {
		element.volume = clampVolume(volume) / 100;
		if (sinkable(element)) element.setSinkId(speaker).catch(() => undefined);
	};
}

/** An audio context destination that plays through the chosen speaker and volume. */
async function outlet(
	context: AudioContext,
	speaker: string,
	volume: number
): Promise<{ input: AudioNode; release: () => void }> {
	const gain = context.createGain();
	gain.gain.value = clampVolume(volume) / 100;
	if (speaker === '' || !supportsSpeakerChoice()) {
		gain.connect(context.destination);
		return { input: gain, release: () => undefined };
	}
	if (sinkable(context)) {
		await context.setSinkId(speaker);
		gain.connect(context.destination);
		return { input: gain, release: () => undefined };
	}
	// A context without speaker selection plays through an element that has it.
	const stream = context.createMediaStreamDestination();
	gain.connect(stream);
	const element = new Audio();
	element.srcObject = stream.stream;
	if (sinkable(element)) await element.setSinkId(speaker);
	await element.play();
	return {
		input: gain,
		release: () => {
			element.pause();
			element.srcObject = null;
		}
	};
}

/** The chosen speaker, else the system default. */
async function outletOrSystem(context: AudioContext, speaker: string, volume: number) {
	try {
		return await outlet(context, speaker, volume);
	} catch {
		return await outlet(context, '', volume);
	}
}

function wait(ms: number, signal: AbortSignal): Promise<void> {
	return new Promise((resolve) => {
		if (signal.aborted) return resolve();
		const done = () => {
			clearTimeout(timer);
			resolve();
		};
		const timer = setTimeout(done, ms);
		signal.addEventListener('abort', done, { once: true });
	});
}

/** Two notes a fifth apart, with start and end in seconds. */
export const tone = [
	{ hz: 659.25, from: 0, to: 0.45 },
	{ hz: 987.77, from: 0.5, to: 1 }
] as const;

const PEAK = 0.4;
const EDGE = 0.04;

/** Plays a test tone locally. */
export async function playTone(speaker: string, volume: number): Promise<void> {
	const context = new AudioContext();
	let release = () => {};
	try {
		const out = await outletOrSystem(context, speaker, volume);
		release = out.release;
		const start = context.currentTime + 0.05;
		for (const note of tone) {
			const oscillator = context.createOscillator();
			oscillator.frequency.value = note.hz;
			const envelope = context.createGain();
			// Soft edges avoid clicks.
			envelope.gain.setValueAtTime(0, start + note.from);
			envelope.gain.linearRampToValueAtTime(PEAK, start + note.from + EDGE);
			envelope.gain.setValueAtTime(PEAK, start + note.to - EDGE);
			envelope.gain.linearRampToValueAtTime(0, start + note.to);
			oscillator.connect(envelope).connect(out.input);
			oscillator.start(start + note.from);
			oscillator.stop(start + note.to);
		}
		await new Promise((resolve) =>
			setTimeout(resolve, (tone[tone.length - 1].to + 0.15) * 1000)
		);
	} finally {
		release();
		await context.close();
	}
}

/**
 * Calls `report` with the track's level about 20 times a second until the returned function is
 * called. The track is not changed; a muted one reads zero.
 */
export function watchLevel(track: MediaStreamTrack, report: (level: number) => void): () => void {
	const context = new AudioContext();
	void context.resume();
	const analyser = context.createAnalyser();
	analyser.fftSize = 1024;
	const source = context.createMediaStreamSource(new MediaStream([track]));
	source.connect(analyser);
	const samples = new Float32Array(analyser.fftSize);
	let shown = 0;
	const timer = setInterval(() => {
		analyser.getFloatTimeDomainData(samples);
		shown = follow(shown, levelOf(samples));
		report(shown);
	}, 50);
	return () => {
		clearInterval(timer);
		source.disconnect();
		void context.close();
	};
}

export type TestPhase = 'recording' | 'playing';

export const RECORD_MS = 3000;

/**
 * Records a few seconds and plays them back; dropped after playing or when `signal` aborts.
 * `phase` reports progress.
 */
export async function testMicrophone(
	track: MediaStreamTrack,
	speaker: string,
	volume: number,
	phase: (phase: TestPhase) => void,
	signal: AbortSignal
): Promise<void> {
	const recorder = new MediaRecorder(new MediaStream([track]));
	const parts: Blob[] = [];
	recorder.addEventListener('dataavailable', (event) => {
		if (event.data.size > 0) parts.push(event.data);
	});
	const stopped = new Promise<void>((resolve) =>
		recorder.addEventListener('stop', () => resolve(), { once: true })
	);
	phase('recording');
	recorder.start();
	await wait(RECORD_MS, signal);
	if (recorder.state !== 'inactive') recorder.stop();
	await stopped;
	if (signal.aborted) return;
	const context = new AudioContext();
	let release = () => {};
	try {
		const recording = await new Blob(parts, { type: recorder.mimeType }).arrayBuffer();
		parts.length = 0;
		const sound = await context.decodeAudioData(recording);
		const out = await outletOrSystem(context, speaker, volume);
		release = out.release;
		const player = context.createBufferSource();
		player.buffer = sound;
		player.connect(out.input);
		phase('playing');
		const ended = new Promise<void>((resolve) =>
			player.addEventListener('ended', () => resolve(), { once: true })
		);
		player.start();
		signal.addEventListener('abort', () => player.stop(), { once: true });
		await ended;
	} finally {
		release();
		await context.close();
	}
}
