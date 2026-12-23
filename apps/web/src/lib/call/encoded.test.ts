// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { keyFramesEncoded, pictureState, SEEN_LIMIT_MS } from './encoded.ts';

const stats = (rows: object[]) =>
	({ forEach: (each: (row: object) => void) => rows.forEach(each) }) as unknown as RTCStatsReport;
const sender = (rows: object[]) =>
	({ getStats: () => Promise.resolve(stats(rows)) }) as unknown as RTCRtpSender;

describe('how many key frames of the picture left our browser', () => {
	it('adds up the layers of the picture and ignores everything else', async () => {
		const rows = [
			{ type: 'outbound-rtp', kind: 'video', keyFramesEncoded: 2 },
			{ type: 'outbound-rtp', kind: 'video', keyFramesEncoded: 3 },
			{ type: 'outbound-rtp', kind: 'audio', keyFramesEncoded: 9 },
			{ type: 'remote-inbound-rtp', kind: 'video', keyFramesEncoded: 7 }
		];
		expect(await keyFramesEncoded(sender(rows))).toBe(5);
	});

	it('is 0 when the browser does not tell, or there is no sender', async () => {
		expect(await keyFramesEncoded(sender([{ type: 'outbound-rtp', kind: 'video' }]))).toBe(0);
		expect(await keyFramesEncoded(undefined)).toBe(0);
	});
});

describe('whether the others have a picture of a camera we turned on', () => {
	it('waits until a key frame has left after the press, and then it is seen', () => {
		expect(pictureState(4, 4, 500)).toBe('waiting');
		expect(pictureState(4, 5, 500)).toBe('seen');
	});

	it('says nobody sees it when no key frame left for the whole limit', () => {
		expect(pictureState(4, 4, SEEN_LIMIT_MS - 1)).toBe('waiting');
		expect(pictureState(4, 4, SEEN_LIMIT_MS)).toBe('unseen');
	});

	it('does not take a counter that went back (a new connection) for a key frame', () => {
		expect(pictureState(4, 1, 500)).toBe('waiting');
	});
});
