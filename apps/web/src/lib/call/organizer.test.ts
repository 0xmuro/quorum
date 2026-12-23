// SPDX-License-Identifier: AGPL-3.0-only

import { beforeAll, describe, expect, it } from 'vitest';
import vectors from '../../../../../spec/test-vectors/invitation.json';
import { loadCoreForTests } from '#lib/core/testing.ts';
import { Invitation } from '#lib/core/pkg/quorum.js';
import { keepOrganizer, newOrganizer, organizerSeed, signAsOrganizer } from './organizer.ts';

beforeAll(() => {
	loadCoreForTests();
});

function storage(): Pick<Storage, 'getItem' | 'setItem'> {
	const kept = new Map<string, string>();
	return { getItem: (key) => kept.get(key) ?? null, setItem: (k, v) => void kept.set(k, v) };
}

describe('the key of an organizer', () => {
	it('is kept for its room alone', async () => {
		const browser = storage();
		const { seed, publicKey } = await newOrganizer();
		expect([seed.length, publicKey.length]).toEqual([32, 32]);
		expect(organizerSeed('one', browser)).toBeNull();
		keepOrganizer('one', seed, browser);
		expect(organizerSeed('one', browser)).toEqual(seed);
		expect(organizerSeed('two', browser)).toBeNull();
		browser.setItem('quorum.organizer.two', 'damaged');
		expect(organizerSeed('two', browser)).toBeNull();
	});

	it('is not there where the browser keeps nothing, and keeping it then fails aloud', () => {
		const closed = {
			getItem: () => {
				throw new Error('denied');
			},
			setItem: () => {
				throw new Error('denied');
			}
		};
		expect(organizerSeed('one', closed)).toBeNull();
		expect(() => keepOrganizer('one', new Uint8Array(32), closed)).toThrow();
	});

	it('signs for the server what the core says, as any Ed25519 can check', async () => {
		const { seed, publicKey } = await newOrganizer();
		const link = Invitation.closedFromRandom(new Uint8Array(48), publicKey);
		const message = link.hostMessage()!;
		const signature = await signAsOrganizer(seed, publicKey, message);
		const checking = await crypto.subtle.importKey(
			'raw',
			publicKey,
			{ name: 'Ed25519' },
			false,
			['verify']
		);
		const holds = crypto.subtle.verify(
			{ name: 'Ed25519' },
			checking,
			signature,
			new Uint8Array(message)
		);
		await expect(holds).resolves.toBe(true);
	});

	it('is named in the pass of a closed room and nowhere in an open one', () => {
		const closed = vectors.accepted.filter((c) => 'host_message' in c);
		expect(closed.length).toBeGreaterThanOrEqual(2);
		for (const { fragment, access } of closed) {
			const link = Invitation.parse(fragment)!;
			expect(link.accessPass()).toBe(access);
			expect(link.organizer()).toHaveLength(32);
		}
		const open = Invitation.parse(vectors.accepted[0].fragment)!;
		expect([open.organizer(), open.hostMessage()]).toEqual([undefined, undefined]);
	});
});
