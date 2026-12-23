// SPDX-License-Identifier: AGPL-3.0-only

import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { copyAssets, wanted } from '../../../tools/pdfjs-assets.mjs';

/** @type {string[]} */
const made = [];
afterEach(() => {
	for (const directory of made.splice(0)) rmSync(directory, { recursive: true, force: true });
});

describe('what of pdf.js goes into the build', () => {
	it('is the Foxit fonts, the character maps and three decoders, each with its licence', () => {
		expect(wanted('standard_fonts', 'FoxitSerif.pfb')).toBe(true);
		expect(wanted('standard_fonts', 'LICENSE_FOXIT')).toBe(true);
		expect(wanted('cmaps', 'UniJIS-UCS2-H.bcmap')).toBe(true);
		expect(wanted('wasm', 'openjpeg.wasm')).toBe(true);
		expect(wanted('wasm', 'LICENSE_QCMS')).toBe(true);
	});

	it('is not the Liberation fonts (GPL-2.0), QuickJS (scripts of a PDF) or anything else', () => {
		expect(wanted('standard_fonts', 'LiberationSans-Regular.ttf')).toBe(false);
		expect(wanted('standard_fonts', 'LICENSE_LIBERATION')).toBe(false);
		expect(wanted('wasm', 'quickjs-eval.wasm')).toBe(false);
		expect(wanted('wasm', 'quickjs-eval.js')).toBe(false);
		expect(wanted('build', 'pdf.mjs')).toBe(false);
	});

	it('is copied as it is wanted, and only that', () => {
		const from = mkdtempSync(join(tmpdir(), 'pdfjs-from-'));
		const out = mkdtempSync(join(tmpdir(), 'pdfjs-out-'));
		made.push(from, out);
		for (const [folder, names] of Object.entries({
			standard_fonts: ['FoxitFixed.pfb', 'LiberationSans-Bold.ttf'],
			cmaps: ['78-H.bcmap', 'README'],
			wasm: ['jbig2.wasm', 'quickjs-eval.wasm']
		})) {
			mkdirSync(join(from, folder));
			for (const name of names) writeFileSync(join(from, folder, name), name);
		}
		expect(copyAssets(from, out)).toBe(3);
		expect(readdirSync(join(out, 'standard_fonts'))).toEqual(['FoxitFixed.pfb']);
		expect(readdirSync(join(out, 'cmaps'))).toEqual(['78-H.bcmap']);
		expect(readdirSync(join(out, 'wasm'))).toEqual(['jbig2.wasm']);
	});
});
