// SPDX-License-Identifier: AGPL-3.0-only

// Organizer key of a closed room: an Ed25519 key of the browser, its seed stored per room in
// `localStorage`. Only its holder can host the room. It is not a link secret.

import { fromHex, SEED_SHAPE, toHex } from './seeds.ts';

type Kept = Pick<Storage, 'getItem' | 'setItem'>;
type Bytes = Uint8Array<ArrayBuffer>;

const ALGORITHM = { name: 'Ed25519' };

const keyFor = (room: string) => `quorum.organizer.${room}`;

/** The stored organizer seed of `room`. */
export function organizerSeed(room: string, storage?: Kept): Bytes | null {
	try {
		const kept = (storage ?? localStorage).getItem(keyFor(room));
		return kept !== null && SEED_SHAPE.test(kept) ? fromHex(kept) : null;
	} catch {
		return null;
	}
}

/** Stores the seed; throws if storage fails, so no unhostable room is made. */
export function keepOrganizer(room: string, seed: Uint8Array, storage?: Kept): void {
	(storage ?? localStorage).setItem(keyFor(room), toHex(seed));
}

function fromBase64Url(text: string): Bytes {
	const padded = text.replaceAll('-', '+').replaceAll('_', '/');
	return Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
}

function toBase64Url(bytes: Uint8Array): string {
	const text = btoa(String.fromCharCode(...bytes));
	return text.replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '');
}

/** A new organizer key: seed to keep and public key for the link. */
export async function newOrganizer(): Promise<{ seed: Bytes; publicKey: Bytes }> {
	const pair = (await crypto.subtle.generateKey(ALGORITHM, true, ['sign', 'verify'])) as {
		privateKey: CryptoKey;
	};
	const { d, x } = await crypto.subtle.exportKey('jwk', pair.privateKey);
	if (!d || !x) throw new Error('the browser gave no key');
	return { seed: fromBase64Url(d), publicKey: fromBase64Url(x) };
}

/** The organizer's signature of `message`. */
export async function signAsOrganizer(
	seed: Uint8Array,
	publicKey: Uint8Array,
	message: Uint8Array
): Promise<Bytes> {
	const jwk = { kty: 'OKP', crv: 'Ed25519', d: toBase64Url(seed), x: toBase64Url(publicKey) };
	const key = await crypto.subtle.importKey('jwk', jwk, ALGORITHM, false, ['sign']);
	return new Uint8Array(await crypto.subtle.sign(ALGORITHM, key, new Uint8Array(message)));
}
