// SPDX-License-Identifier: AGPL-3.0-only

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const ORIGIN = 'https://call.example.org';

/** A page at ORIGIN with or without Trusted Types, and the policy requests. */
function page(withTypes: boolean) {
	const asked: string[] = [];
	const made: string[] = [];
	vi.stubGlobal('location', { href: `${ORIGIN}/r/abc`, origin: ORIGIN, protocol: 'https:' });
	if (withTypes) {
		vi.stubGlobal('trustedTypes', {
			createPolicy(name: string, rules: { createScriptURL(input: string): string }) {
				made.push(name);
				return {
					createScriptURL(input: string) {
						asked.push(input);
						return { trusted: rules.createScriptURL(input) };
					}
				};
			}
		});
	}
	return { asked, made };
}

beforeEach(() => vi.resetModules());
afterEach(() => vi.unstubAllGlobals());

describe('the address of a worker', () => {
	it('is trusted through the one policy of ours, made once', async () => {
		const { asked, made } = page(true);
		const { trustedScriptUrl, POLICY_NAME } = await import('./trusted.ts');
		expect(trustedScriptUrl('/_app/immutable/workers/w.js')).toEqual({
			trusted: `${ORIGIN}/_app/immutable/workers/w.js`
		});
		trustedScriptUrl(`${ORIGIN}/a.js`);
		expect(asked).toEqual([`${ORIGIN}/_app/immutable/workers/w.js`, `${ORIGIN}/a.js`]);
		expect(made).toEqual([POLICY_NAME]);
	});

	it('is never one of another origin, however it is written', async () => {
		page(true);
		const { trustedScriptUrl } = await import('./trusted.ts');
		for (const address of [
			'https://evil.example/w.js',
			'//evil.example/w.js',
			'http://call.example.org/w.js',
			'https://call.example.org.evil.example/w.js',
			'blob:https://call.example.org/uuid',
			'data:text/javascript,1'
		]) {
			expect(() => trustedScriptUrl(address), address).toThrow(/another origin/);
		}
	});

	it('is the plain address where the browser has no Trusted Types', async () => {
		page(false);
		const { trustedScriptUrl } = await import('./trusted.ts');
		expect(trustedScriptUrl('/w.js')).toBe(`${ORIGIN}/w.js`);
		expect(() => trustedScriptUrl('https://evil.example/w.js')).toThrow(/another origin/);
	});
});
