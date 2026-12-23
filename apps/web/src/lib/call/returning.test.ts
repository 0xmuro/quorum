// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { seedFor } from './returning.ts';

function storage(): Pick<Storage, 'getItem' | 'setItem'> {
	const kept = new Map<string, string>();
	return { getItem: (key) => kept.get(key) ?? null, setItem: (k, v) => void kept.set(k, v) };
}

describe('the key a tab comes back with', () => {
	it('is the same for a room as long as the tab keeps it, and another for another room', () => {
		const tab = storage();
		const first = seedFor('one', tab);
		expect(first).toHaveLength(32);
		expect(first.some((byte) => byte !== 0)).toBe(true);
		expect(seedFor('one', tab)).toEqual(first);
		expect(seedFor('two', tab)).not.toEqual(first);
		expect(seedFor('one', storage())).not.toEqual(first);
	});

	it('is made anew if what is kept is damaged or the tab may keep nothing', () => {
		const damaged = storage();
		damaged.setItem('quorum.return.one', 'zz');
		expect(seedFor('one', damaged)).toHaveLength(32);
		const closed = {
			getItem: () => {
				throw new Error('denied');
			},
			setItem: () => {
				throw new Error('denied');
			}
		};
		expect(seedFor('one', closed)).toHaveLength(32);
	});
});
