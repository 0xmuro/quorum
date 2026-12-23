// SPDX-License-Identifier: AGPL-3.0-only

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';
import { en } from './en.ts';
import { codes } from './language.ts';
import { ru } from './ru.ts';

type Shape = string | { [key: string]: Shape };

/** Shape of a catalog: keys, and function arity. */
function shapeOf(value: unknown): Shape {
	if (typeof value === 'function') return `function/${value.length}`;
	if (typeof value === 'string') return 'string';
	if (typeof value === 'object' && value !== null) {
		return Object.fromEntries(Object.entries(value).map(([key, part]) => [key, shapeOf(part)]));
	}
	return typeof value;
}

/** All strings of a catalog with their paths. */
function stringsOf(value: unknown, path = ''): [string, string][] {
	if (typeof value === 'string') return [[path, value]];
	if (typeof value !== 'object' || value === null) return [];
	return Object.entries(value).flatMap(([key, part]) =>
		stringsOf(part, path ? `${path}.${key}` : key)
	);
}

const root = new URL('../../', import.meta.url).pathname;

function sources(folder: string): string[] {
	return readdirSync(folder).flatMap((name) => {
		const path = join(folder, name);
		if (statSync(path).isDirectory())
			return name === 'pkg' || name === 'room-pkg' ? [] : sources(path);
		return /\.(ts|svelte|css)$/.test(name) && !/\.test\.ts$/.test(name) ? [path] : [];
	});
}

describe('the catalogs of words', () => {
	it('are one for each language the app has, each under its own code', () => {
		expect(codes).toEqual(['ru', 'en']);
		expect([ru.code, en.code]).toEqual(['ru', 'en']);
	});

	it('have the same names in the same shapes: nothing is missing in a language, nothing is extra', () => {
		expect(shapeOf(en)).toEqual(shapeOf(ru));
	});

	it('have no empty word', () => {
		for (const [path, text] of [...stringsOf(ru), ...stringsOf(en)]) {
			expect(text.trim().length, path).toBeGreaterThan(0);
		}
	});

	it('have the English with no Russian letter in it, and the Russian with no English sentence of its own', () => {
		for (const [path, text] of stringsOf(en)) expect(text, path).not.toMatch(/[А-Яа-яЁё]/);
		for (const [path, text] of stringsOf(ru)) {
			if (path === 'code') continue;
			// Product names stay Latin; a lowercase English sentence is not Russian.
			expect(text, path).not.toMatch(/\b(the|and|you|your|please)\b/);
		}
	});

	it('say a different thing in each language, but for the few words that are one in both', () => {
		const english = new Map(stringsOf(en));
		const same = stringsOf(ru)
			.filter(([path, text]) => english.get(path) === text)
			.map(([path]) => path);
		expect(same).toEqual(['titles.start']);
	});

	it('carry the name and the keys that are given to the words that take them', () => {
		for (const m of [ru, en]) {
			expect(m.devices.system('MacBook')).toContain('MacBook');
			expect(m.devices.system('')).not.toContain('()');
			expect(m.toggles.withKeys('Mic', 'Ctrl+D')).toContain('Mic');
			expect(m.toggles.withKeys('Mic', 'Ctrl+D')).toContain('Ctrl+D');
			expect(m.problems.lost('microphone', 'AirPods')).toContain('AirPods');
			expect(m.problems.lost('camera', 'C920')).toContain('C920');
		}
	});
});

describe('the words of the interface', () => {
	// A string outside the catalogs never reaches English. Lines where Russian is data are marked
	// `i18n-exempt` with a reason.
	it('are all in the catalogs: the source has no Russian letter outside the Russian catalog', () => {
		const found: string[] = [];
		for (const path of sources(root)) {
			if (path.endsWith('/i18n/ru.ts')) continue;
			readFileSync(path, 'utf8')
				.split('\n')
				.forEach((line, index) => {
					if (/[А-Яа-яЁё]/.test(line) && !line.includes('i18n-exempt'))
						found.push(`${relative(root, path)}:${index + 1}`);
				});
		}
		expect(found).toEqual([]);
	});
});
