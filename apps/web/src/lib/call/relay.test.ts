// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { fingerprintOf } from './relay.ts';

const HEX = Array.from({ length: 32 }, (_, at) => at.toString(16).padStart(2, '0').toUpperCase());
const SHOWN = HEX.join(':');

describe('the certificate an offer shows', () => {
	it('is read from the line a browser writes, in either case', () => {
		const bytes = Uint8Array.from({ length: 32 }, (_, at) => at);
		for (const sdp of [
			`v=0\r\na=fingerprint:sha-256 ${SHOWN}\r\n`,
			`a=fingerprint:SHA-256 ${SHOWN.toLowerCase()}\n`
		]) {
			expect(fingerprintOf(sdp)).toEqual(bytes);
		}
	});

	it('is the same on every line, as Chrome writes it on each line of media', () => {
		const line = `a=fingerprint:sha-256 ${SHOWN}\r\n`;
		expect(fingerprintOf(`m=audio 9\r\n${line}m=video 9\r\n${line}`)).not.toBeNull();
		const other = `a=fingerprint:sha-256 ${HEX.reverse().join(':')}\r\n`;
		expect(fingerprintOf(`${line}${other}`)).toBeNull();
	});

	it('is nothing for a line that is not SHA-256 or not well made, and for none', () => {
		expect(fingerprintOf('')).toBeNull();
		expect(fingerprintOf('v=0\r\nm=audio 9\r\n')).toBeNull();
		expect(fingerprintOf(`a=fingerprint:sha-1 ${SHOWN}\r\n`)).toBeNull();
		expect(fingerprintOf(`a=fingerprint:sha-256 ${SHOWN.slice(3)}\r\n`)).toBeNull();
		expect(fingerprintOf(`a=fingerprint:sha-256 ${SHOWN}:AA\r\n`)).toBeNull();
		expect(fingerprintOf(`a=fingerprint:sha-256 ${SHOWN.replace('01', 'ZZ')}\r\n`)).toBeNull();
	});
});
