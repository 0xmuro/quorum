// SPDX-License-Identifier: AGPL-3.0-only

// Text encoding of a signing key seed in browser storage.

export const SEED_SHAPE = /^[0-9a-f]{64}$/;

export function toHex(bytes: Uint8Array): string {
	return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

export function fromHex(text: string): Uint8Array<ArrayBuffer> {
	return Uint8Array.from(text.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
}
