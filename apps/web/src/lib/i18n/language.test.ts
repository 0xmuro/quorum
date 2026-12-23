// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import {
	codes,
	keepChoice,
	languageNames,
	loadChoice,
	resolveCode,
	systemCode
} from './language.ts';

function storage(initial?: string) {
	const kept = new Map<string, string>();
	if (initial !== undefined) kept.set('quorum.language', initial);
	return {
		getItem: (key: string) => kept.get(key) ?? null,
		setItem: (key: string, value: string) => void kept.set(key, value),
		removeItem: (key: string) => void kept.delete(key),
		size: () => kept.size
	};
}

describe('the language of the system', () => {
	it('is the first of the browser’s languages that the app has, with a region or without', () => {
		expect(systemCode(['ru-RU', 'en-US'])).toBe('ru');
		expect(systemCode(['en-GB'])).toBe('en');
		expect(systemCode(['de-DE', 'ru', 'en'])).toBe('ru');
		expect(systemCode(['RU'])).toBe('ru');
	});

	it('is English where the app has none of the languages, or the browser names none', () => {
		expect(systemCode(['de-DE', 'fr'])).toBe('en');
		expect(systemCode([])).toBe('en');
		expect(systemCode(['', 'x-'])).toBe('en');
	});

	it('is not a language that only looks like one: "rus" and "english" are not "ru" and "en"', () => {
		expect(systemCode(['rus', 'fr'])).toBe('en');
		expect(systemCode(['english', 'ru'])).toBe('ru');
	});

	it('gives way to a choice that was made', () => {
		expect(resolveCode('en', ['ru-RU'])).toBe('en');
		expect(resolveCode('ru', ['en-US'])).toBe('ru');
		expect(resolveCode('system', ['ru-RU'])).toBe('ru');
	});
});

describe('the names of the languages', () => {
	it('are one for each language, each different, and neither of them is in the other’s script', () => {
		expect(Object.keys(languageNames)).toEqual([...codes]);
		expect(new Set(Object.values(languageNames)).size).toBe(codes.length);
		expect(languageNames.en).not.toMatch(/[А-Яа-яЁё]/);
	});
});

describe('the choice of the language', () => {
	it('is "as in the system" until made, kept, and leaves nothing behind when taken back', () => {
		const browser = storage();
		expect(loadChoice(browser)).toBe('system');
		keepChoice('en', browser);
		expect(loadChoice(browser)).toBe('en');
		keepChoice('system', browser);
		expect([loadChoice(browser), browser.size()]).toEqual(['system', 0]);
	});

	it('is "as in the system" for what is not a choice', () => {
		expect(loadChoice(storage('fr'))).toBe('system');
		expect(loadChoice(storage('{"a":1}'))).toBe('system');
		expect(loadChoice(storage(''))).toBe('system');
		expect(loadChoice(storage('system'))).toBe('system');
	});

	it('is, without a complaint, "as in the system" where the browser keeps nothing', () => {
		const denied = () => {
			throw new Error('denied');
		};
		const closed = { getItem: denied, setItem: denied, removeItem: denied };
		expect(loadChoice(closed)).toBe('system');
		expect(() => keepChoice('en', closed)).not.toThrow();
	});
});
