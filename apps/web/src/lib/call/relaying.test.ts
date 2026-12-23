// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { keepRelayOnly, relayOnly, usable } from './relaying.ts';

function storage() {
	const kept = new Map<string, string>();
	return {
		getItem: (key: string) => kept.get(key) ?? null,
		setItem: (key: string, value: string) => void kept.set(key, value),
		removeItem: (key: string) => void kept.delete(key),
		size: () => kept.size
	};
}

describe('the choice to go through the relay only', () => {
	it('is off until made, kept, and leaves nothing behind when taken back', () => {
		const browser = storage();
		expect(relayOnly(browser)).toBe(false);
		keepRelayOnly(true, browser);
		expect(relayOnly(browser)).toBe(true);
		keepRelayOnly(false, browser);
		expect([relayOnly(browser), browser.size()]).toEqual([false, 0]);
	});

	it('is off, without a complaint, where the browser keeps nothing', () => {
		const denied = () => {
			throw new Error('denied');
		};
		const closed = { getItem: denied, setItem: denied, removeItem: denied };
		expect(relayOnly(closed)).toBe(false);
		expect(() => keepRelayOnly(true, closed)).not.toThrow();
	});
});

describe('the candidates of the other member that a connection through the relay only can use', () => {
	const host = 'candidate:1 1 udp 2122260223 192.0.2.7 50000 typ host generation 0';
	const reflexive =
		'candidate:2 1 udp 1686052607 198.51.100.4 50000 typ srflx raddr 0.0.0.0 rport 0';
	const relay = 'candidate:3 1 udp 41885439 203.0.113.9 60000 typ relay raddr 0.0.0.0 rport 0';

	it('are its relays and the end of its candidates, and no other address', () => {
		expect([host, reflexive, relay, ''].map((candidate) => usable(candidate, true))).toEqual([
			false,
			false,
			true,
			true
		]);
	});

	it('are all of them for a connection that shows its address', () => {
		expect([host, reflexive, relay, ''].map((candidate) => usable(candidate, false))).toEqual([
			true,
			true,
			true,
			true
		]);
	});

	it('are not taken for relays by a word of the address', () => {
		expect(
			usable('candidate:4 1 udp 1 192.0.2.7 50000 typ host generation 0 ufrag relay', true)
		).toBe(false);
	});
});
