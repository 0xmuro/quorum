// SPDX-License-Identifier: AGPL-3.0-only

// Seed of the key this tab holds in a room, kept in `sessionStorage` so a reload returns without
// asking again. Not a link secret: without the invitation it opens nothing.

import { fromHex, SEED_SHAPE, toHex } from './seeds.ts';

const SEED_BYTES = 32;

/** The seed for `room`, created if absent. */
export function seedFor(room: string, storage?: Pick<Storage, 'getItem' | 'setItem'>): Uint8Array {
	const key = `quorum.return.${room}`;
	try {
		const kept = (storage ?? sessionStorage).getItem(key);
		if (kept !== null && SEED_SHAPE.test(kept)) return fromHex(kept);
	} catch {
		// A tab without storage is a stranger each time.
	}
	const seed = crypto.getRandomValues(new Uint8Array(SEED_BYTES));
	try {
		(storage ?? sessionStorage).setItem(key, toHex(seed));
	} catch {
		// As above.
	}
	return seed;
}
