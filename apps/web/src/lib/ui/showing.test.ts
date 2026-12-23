// SPDX-License-Identifier: AGPL-3.0-only

import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { hearing, showing } from './showing.ts';

class Stream {
	readonly #tracks: { kind: string }[];
	constructor(tracks: { kind: string }[]) {
		this.#tracks = tracks;
	}
	getTracks() {
		return this.#tracks;
	}
}

beforeEach(() => vi.stubGlobal('MediaStream', Stream));
afterEach(() => vi.unstubAllGlobals());

const audio = { kind: 'audio' };
const video = { kind: 'video' };
const both = new Stream([audio, video]) as unknown as MediaStream;

function given(attach: (element: never) => void) {
	const element = { srcObject: null as Stream | null, requestVideoFrameCallback: vi.fn() };
	attach(element as never);
	return element.srcObject?.getTracks() ?? null;
}

test('the picture and the sound take separate elements', () => {
	expect(given(showing(both))).toEqual([video]);
	expect(given(hearing(both))).toEqual([audio]);
});

test('an element gets no stream without a track of its kind', () => {
	expect(given(showing(new Stream([audio]) as unknown as MediaStream))).toBeNull();
	expect(given(hearing(new Stream([video]) as unknown as MediaStream))).toBeNull();
	expect(given(hearing(null))).toBeNull();
});

test('the same tracks do not restart an element', () => {
	const element = { srcObject: null as Stream | null };
	hearing(both)(element as never);
	const first = element.srcObject;
	hearing(new Stream([audio, video]) as unknown as MediaStream)(element as never);
	expect(element.srcObject).toBe(first);
	hearing(new Stream([{ kind: 'audio' }]) as unknown as MediaStream)(element as never);
	expect(element.srcObject).not.toBe(first);
});
