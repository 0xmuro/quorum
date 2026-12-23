// SPDX-License-Identifier: AGPL-3.0-only

// The founder key, given by the node operator, lets this browser open new rooms; kept until
// forgotten.

type Kept = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

const NAME = 'quorum.founderKey';
/** 32 bytes as base64url. */
const SHAPE = /^[A-Za-z0-9_-]{43}$/;

/** `text` as a key with pasted spaces removed, or `null`. */
export function readFounderKey(text: string): string | null {
	const key = text.trim();
	return SHAPE.test(key) ? key : null;
}

export function founderKey(storage?: Kept): string | null {
	try {
		return readFounderKey((storage ?? localStorage).getItem(NAME) ?? '');
	} catch {
		return null;
	}
}

export function keepFounderKey(key: string, storage?: Kept): void {
	try {
		(storage ?? localStorage).setItem(NAME, key);
	} catch {
		// Without storage the key ends with the page.
	}
}

export function forgetFounderKey(storage?: Kept): void {
	try {
		(storage ?? localStorage).removeItem(NAME);
	} catch {
		// Nothing was stored.
	}
}
