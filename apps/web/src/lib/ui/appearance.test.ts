// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { applyTheme, keepTheme, loadTheme } from './appearance.ts';

function storage(initial?: string) {
	const kept = new Map<string, string>();
	if (initial !== undefined) kept.set('quorum.theme', initial);
	return {
		getItem: (key: string) => kept.get(key) ?? null,
		setItem: (key: string, value: string) => void kept.set(key, value),
		removeItem: (key: string) => void kept.delete(key),
		size: () => kept.size
	};
}

describe('the choice of the theme', () => {
	it('is the system’s until made, kept, and leaves nothing behind when taken back', () => {
		const browser = storage();
		expect(loadTheme(browser)).toBe('system');
		keepTheme('dark', browser);
		expect(loadTheme(browser)).toBe('dark');
		keepTheme('light', browser);
		expect(loadTheme(browser)).toBe('light');
		keepTheme('system', browser);
		expect([loadTheme(browser), browser.size()]).toEqual(['system', 0]);
	});

	it('is the system’s for what is not a theme, and without a complaint where nothing is kept', () => {
		expect(loadTheme(storage('cream'))).toBe('system');
		expect(loadTheme(storage('  dark'))).toBe('system');
		const denied = () => {
			throw new Error('denied');
		};
		const closed = { getItem: denied, setItem: denied, removeItem: denied };
		expect(loadTheme(closed)).toBe('system');
		expect(() => keepTheme('dark', closed)).not.toThrow();
	});
});

describe('the theme put on the page', () => {
	it('is named on the root, and taken off to leave it to the system', () => {
		const root: { dataset: DOMStringMap } = { dataset: {} };
		applyTheme('dark', root);
		expect(root.dataset.theme).toBe('dark');
		applyTheme('light', root);
		expect(root.dataset.theme).toBe('light');
		applyTheme('system', root);
		expect('theme' in root.dataset).toBe(false);
	});
});
