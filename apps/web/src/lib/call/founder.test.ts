// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { forgetFounderKey, founderKey, keepFounderKey, readFounderKey } from './founder.ts';

const key = 'Aa0_-'.repeat(8) + 'xyz';

function storage(): Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> {
	const kept = new Map<string, string>();
	return {
		getItem: (name) => kept.get(name) ?? null,
		setItem: (name, value) => void kept.set(name, value),
		removeItem: (name) => void kept.delete(name)
	};
}

const refusing = () => {
	throw new Error('no storage');
};

describe('the founder key', () => {
	it('is 43 characters of base64url, spaces around them aside', () => {
		expect(readFounderKey(` ${key}\n`)).toBe(key);
		for (const text of ['', key.slice(1), `${key}a`, `${key.slice(1)}+`, `${key.slice(1)} `])
			expect(readFounderKey(text)).toBeNull();
	});

	it('is kept until forgotten', () => {
		const kept = storage();
		expect(founderKey(kept)).toBeNull();
		keepFounderKey(key, kept);
		expect(founderKey(kept)).toBe(key);
		forgetFounderKey(kept);
		expect(founderKey(kept)).toBeNull();
	});

	it('does without a storage that refuses', () => {
		const none = { getItem: refusing, setItem: refusing, removeItem: refusing };
		expect(founderKey(none)).toBeNull();
		expect(() => keepFounderKey(key, none)).not.toThrow();
		expect(() => forgetFounderKey(none)).not.toThrow();
	});
});
