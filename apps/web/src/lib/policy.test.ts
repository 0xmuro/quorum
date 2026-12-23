// SPDX-License-Identifier: AGPL-3.0-only

// The page policy lives in `quorum-edge` (Rust) and allows what SvelteKit and Svelte do by name or
// hash; an upgrade that changes it fails here, not in a browser.

import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { POLICY_NAME } from './trusted.ts';

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
const edge = read('../../../../crates/quorum-edge/src/headers.rs');
const root = read('../../node_modules/@sveltejs/kit/src/runtime/components/root.svelte');
const reconciler = read('../../node_modules/svelte/src/internal/client/dom/reconciler.js');

/** The policy as joined from the Rust source. */
function policy(): Map<string, string> {
	const block = /const DEFAULT_CSP: &str = concat!\(([\s\S]*?)\n\);/.exec(edge)?.[1] ?? '';
	const text = [...block.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((piece) => piece[1]).join('');
	return new Map(
		text
			.split(';')
			.map((directive) => directive.trim())
			.filter(Boolean)
			.map((directive) => {
				const [name, ...sources] = directive.split(/\s+/);
				return [name, sources.join(' ')] as [string, string];
			})
	);
}

describe('the policy of quorum-edge against the code it lets run', () => {
	it('is found in the Rust source', () => {
		expect(policy().get('default-src')).toBe("'none'");
	});

	it('allows by hash exactly the style attributes SvelteKit writes into its markup', () => {
		const written = [...root.matchAll(/\sstyle="([^"{}]*)"/g)].map((match) => match[1]);
		expect(written.length, 'the announcer of SvelteKit').toBeGreaterThan(0);
		const hashes = written.map(
			(style) => `'sha256-${createHash('sha256').update(style).digest('base64')}'`
		);
		const allowed = policy().get('style-src-attr')?.split(' ') ?? [];
		expect(allowed.filter((source) => source !== "'unsafe-hashes'").sort()).toEqual(
			hashes.sort()
		);
		expect(allowed).toContain("'unsafe-hashes'");
	});

	it('names the policies of Trusted Types that Svelte and the page make, and no other', () => {
		const svelte = /createPolicy\('([^']+)'/.exec(reconciler)?.[1];
		expect(svelte).toBe('svelte-trusted-html');
		const names = policy().get('trusted-types')?.split(' ').sort();
		expect(names).toEqual([POLICY_NAME, svelte].sort());
		expect(policy().get('require-trusted-types-for')).toBe("'script'");
	});

	it('has no source that lets code or data come from anywhere but the page', () => {
		const forbidden = [
			'unsafe-inline',
			'unsafe-eval',
			'blob:',
			'data:',
			'http:',
			'https:',
			'wss:',
			'ws:',
			'*'
		];
		for (const [directive, sources] of policy()) {
			for (const source of sources.split(' ')) {
				expect(forbidden, `${directive} ${source}`).not.toContain(
					source.replaceAll("'", '')
				);
			}
		}
	});
});
