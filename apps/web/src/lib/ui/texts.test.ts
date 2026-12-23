// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { idleView, type CallView } from '#lib/call/host.ts';
import { loadCoreForTests } from '#lib/core/testing.ts';
import { CallPhase, Failure, PeerStatus } from '#lib/core/pkg/quorum.js';
import { en } from '#lib/i18n/en.ts';
import type { Messages } from '#lib/i18n/messages.ts';
import { ru } from '#lib/i18n/ru.ts';
import type { RoomProblem } from '#lib/room/messages.ts';
import {
	accessText,
	controlLostTrouble,
	elapsed,
	linkTrouble,
	lostTrouble,
	stayOf,
	stayText,
	testLabel,
	troubleOf,
	type Stay
} from './texts.ts';

loadCoreForTests();

const inRoom: CallView = { ...idleView, phase: CallPhase.InCall };

describe('what the stay in a room is', () => {
	const cases: [Stay, Partial<CallView>][] = [
		['idle', { phase: CallPhase.Idle }],
		['joining', { phase: CallPhase.Joining }],
		['waiting', { waiting: true }],
		['agreeing', { others: 1 }],
		['alone', {}],
		['connecting', { secured: 2, others: 1, peer: PeerStatus.Connecting }],
		['connected', { secured: 2, others: 1, peer: PeerStatus.Connected }]
	];

	it.each(cases)('is %s', (stay, part) => {
		expect(stayOf({ ...inRoom, ...part })).toBe(stay);
	});

	it('is not waiting once the keys are held', () => {
		const view = { ...inRoom, waiting: true, secured: 2, peer: PeerStatus.Connected };
		expect(stayOf(view)).toBe('connected');
	});
});

// State codes are the same in every language; words differ.
describe.each([ru, en])('the words of a state, in $code', (m: Messages) => {
	const failed = (failure: Failure, part: Partial<CallView> = {}) =>
		troubleOf(m, null, { ...inRoom, failure, ...part }, false, false);
	const states: Stay[] = [
		'idle',
		'joining',
		'waiting',
		'agreeing',
		'alone',
		'connecting',
		'connected'
	];

	it('has words of its own for each stay, and names the organizer to one who waits at a closed room', () => {
		const words = states.map((stay) => stayText(m, stay, false));
		expect(new Set(words).size).toBe(states.length);
		expect(words.every((text) => text.length > 0)).toBe(true);
		expect(stayText(m, 'waiting', true)).not.toBe(stayText(m, 'waiting', false));
		expect(stayText(m, 'waiting', true)).toBe(m.stay.waitingClosed);
	});

	it('is nothing while nothing is wrong', () => {
		expect(troubleOf(m, null, inRoom, false, false)).toBeNull();
	});

	it('tells the page’s own problem before the room’s, and the room’s before a failure', () => {
		const view = { ...inRoom, problem: 'excluded' as const, failure: Failure.MediaFailed };
		expect(troubleOf(m, 'devices', view, false, false)?.code).toBe('session:devices');
		expect(troubleOf(m, null, view, false, false)?.code).toBe('room:excluded');
		expect(failed(Failure.MediaFailed)?.code).toBe('failure:MediaFailed');
	});

	it('has a code and words of its own for every failure', () => {
		const all = Object.values(Failure).filter(
			(value): value is Failure => typeof value === 'number' && value !== Failure.None
		);
		expect(all.length).toBeGreaterThan(8);
		const troubles = all.map((failure) => failed(failure));
		expect(troubles.map((t) => t?.code)).toEqual(all.map((f) => `failure:${Failure[f]}`));
		expect(new Set(troubles.map((t) => t?.text)).size).toBe(all.length);
	});

	it('has words of its own for every way a room ends a stay', () => {
		const problems: Record<RoomProblem, true> = {
			noAnswer: true,
			refused: true,
			excluded: true,
			replaced: true,
			declined: true,
			taken: true,
			outOfStep: true,
			broken: true,
			elsewhere: true,
			changed: true
		};
		const texts = Object.keys(problems).map(
			(problem) =>
				troubleOf(m, null, { ...inRoom, problem: problem as RoomProblem }, false, false)
					?.text
		);
		expect(new Set(texts).size).toBe(texts.length);
	});

	it('says who did not let in, in a closed room', () => {
		const view = { ...inRoom, problem: 'noAnswer' as const };
		expect(troubleOf(m, null, view, true, false)?.text).toBe(m.problems.organizerNoAnswer);
		expect(troubleOf(m, null, view, false, false)?.text).toBe(m.problems.rooms.noAnswer);
	});

	it('says a connection goes on being tried only while the keys are held', () => {
		expect(failed(Failure.PeerTimedOut, { secured: 2 })?.text).toContain(m.problems.retry);
		expect(failed(Failure.PeerTimedOut)?.text).not.toContain(m.problems.retry);
		expect(failed(Failure.RoomFull, { secured: 2 })?.text).not.toContain(m.problems.retry);
	});

	it('names the relay when a call that must use it fails to connect', () => {
		const view = { ...inRoom, failure: Failure.MediaFailed };
		expect(troubleOf(m, null, view, false, true)?.text).toContain(m.problems.relay);
		expect(troubleOf(m, null, view, false, false)?.text).not.toContain(m.problems.relay);
	});

	it('tells the problems of a link apart', () => {
		const kinds = ['missing', 'damaged', 'newer', 'elsewhere', 'core'] as const;
		const troubles = kinds.map((kind) => linkTrouble(m, kind));
		expect(troubles.map((t) => t.code)).toEqual(kinds.map((kind) => `link:${kind}`));
		expect(new Set(troubles.map((t) => t.text)).size).toBe(kinds.length);
	});

	it('tells a camera or a microphone that is missing from one that is not allowed', () => {
		const codes = (['devices', 'camera-missing', 'microphone-missing'] as const).map(
			(problem) => troubleOf(m, problem, inRoom, false, false)
		);
		expect(codes.map((t) => t?.code)).toEqual([
			'session:devices',
			'session:camera-missing',
			'session:microphone-missing'
		]);
		expect(new Set(codes.map((t) => t?.text)).size).toBe(3);
	});

	it('names a device that went away and says where to choose another, never choosing for the person', () => {
		const microphone = lostTrouble(m, { kind: 'microphone', name: 'AirPods' });
		const camera = lostTrouble(m, { kind: 'camera', name: 'Logitech C920' });
		expect([microphone.code, microphone.section]).toEqual(['device:lost', 'sound']);
		expect([camera.code, camera.section]).toEqual(['device:lost', 'video']);
		expect(microphone.text).toContain('AirPods');
		expect(camera.text).toContain('Logitech C920');
		expect(microphone.text).not.toBe(camera.text);
		// A nameless device gets no empty quotes.
		expect(lostTrouble(m, { kind: 'microphone', name: '  ' }).text).not.toMatch(/«\s*»|“\s*”/);
	});

	it('has a word for the loss of the server', () => {
		expect(controlLostTrouble(m)).toEqual({
			code: 'control:lost',
			text: m.problems.controlLost
		});
	});

	it('says what the test of the microphone is doing, one thing at a time, and why no device is shown', () => {
		const words = [null, 'recording', 'playing'].map((phase) =>
			testLabel(m, phase as 'recording' | 'playing' | null)
		);
		expect(new Set(words).size).toBe(3);
		expect(accessText(m, false)).not.toBe(accessText(m, true));
	});
});

describe('the Russian of a state', () => {
	it('names the organizer, and a lost device by its own noun', () => {
		expect(stayText(ru, 'waiting', true)).toContain('организатор');
		expect(stayText(ru, 'waiting', false)).not.toContain('организатор');
		expect(lostTrouble(ru, { kind: 'microphone', name: 'AirPods Марии' }).text).toBe(
			'Микрофон «AirPods Марии» пропал. Выберите другой.'
		);
		expect(lostTrouble(ru, { kind: 'camera', name: 'Logitech C920' }).text).toBe(
			'Камера «Logitech C920» пропала. Выберите другую.'
		);
		expect(lostTrouble(ru, { kind: 'microphone', name: '  ' }).text).toBe(
			'Микрофон пропал. Выберите другой.'
		);
		expect(troubleOf(ru, 'camera-missing', inRoom, false, false)?.text).toContain('без видео');
	});
});

describe('the English of a state', () => {
	it('names a lost device and asks for another', () => {
		expect(lostTrouble(en, { kind: 'microphone', name: 'AirPods' }).text).toBe(
			'Microphone “AirPods” was disconnected. Choose another.'
		);
		expect(lostTrouble(en, { kind: 'camera', name: '' }).text).toBe(
			'Camera was disconnected. Choose another.'
		);
	});
});

describe('the time of a call', () => {
	it('is shown in minutes and seconds, then with hours', () => {
		expect(elapsed(0)).toBe('00:00');
		expect(elapsed(252_900)).toBe('04:12');
		expect(elapsed(3_600_000 + 62_000)).toBe('1:01:02');
		expect(elapsed(-5)).toBe('00:00');
	});
});
