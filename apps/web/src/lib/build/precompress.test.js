// SPDX-License-Identifier: AGPL-3.0-only

import { createHash } from 'node:crypto';
import { brotliCompressSync, brotliDecompressSync, constants } from 'node:zlib';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { check, compress, prepare } from '../../../tools/precompress.mjs';

/** Highly compressible text. */
/** @param {string} marker */
const code = (marker) => `export const ${marker} = (a, b) => a + b;\n`.repeat(200);
/** A realistic chunk whose brotli is not tiny. */
const chunk = () =>
	Array.from(
		{ length: 400 },
		(_, n) => `const v${n} = '${createHash('sha256').update(`v${n}`).digest('hex')}';`
	).join('\n');

/** Deterministic incompressible bytes from a hash. */
const noise = () =>
	Buffer.concat(
		Array.from({ length: 128 }, (_, n) => createHash('sha256').update(`noise ${n}`).digest())
	);

/** @type {string} */
let directory;
beforeEach(() => {
	directory = mkdtempSync(join(tmpdir(), 'precompress-'));
	mkdirSync(join(directory, '_app'));
	writeFileSync(join(directory, 'index.html'), `<!doctype html>${'<p>page</p>'.repeat(100)}`);
	writeFileSync(join(directory, '_app', 'app.js'), code('app'));
	writeFileSync(
		join(directory, '_app', 'engine.wasm'),
		Buffer.concat([Buffer.from('\0asm'), Buffer.alloc(5000, 7)])
	);
	writeFileSync(join(directory, '_app', 'big.js'), chunk());
	writeFileSync(join(directory, '_app', 'noise.js'), noise());
	writeFileSync(join(directory, '_app', 'tiny.js'), 'x');
	writeFileSync(join(directory, '_app', 'picture.png'), code('png'));
});
afterEach(() => rmSync(directory, { recursive: true, force: true }));

const names = () => readdirSync(directory, { recursive: true }).map(String).sort();

describe('brotli prepared at build time', () => {
	it('decodes to the same bytes, and is the same bytes every time', () => {
		const original = Buffer.from(code('x'));
		const first = compress(original);
		expect(first.equals(compress(original))).toBe(true);
		expect(brotliDecompressSync(first).equals(original)).toBe(true);
		expect(first.length).toBeLessThan(original.length / 10);
	});

	it('is made for what shrinks and has a type that browsers decode, and for nothing else', () => {
		const report = prepare(directory);
		expect(names()).toEqual(
			[
				'_app',
				'_app/app.js',
				'_app/app.js.br',
				'_app/big.js',
				'_app/big.js.br',
				'_app/engine.wasm',
				'_app/engine.wasm.br',
				'_app/noise.js',
				'_app/picture.png',
				'_app/tiny.js',
				'index.html',
				'index.html.br'
			].sort()
		);
		expect(report.written).toBe(4);
		for (const file of ['_app/app.js', '_app/big.js', '_app/engine.wasm', 'index.html']) {
			const original = readFileSync(join(directory, file));
			const prepared = readFileSync(join(directory, `${file}.br`));
			expect(brotliDecompressSync(prepared).equals(original), file).toBe(true);
			expect(prepared.length, file).toBeLessThan(original.length);
		}
	});

	it('is not made again for a file that already is a brotli, and a second run changes nothing', () => {
		const first = prepare(directory);
		const before = names().map((name) => [
			name,
			name.endsWith('.br') ? readFileSync(join(directory, name)).toString('base64') : ''
		]);
		const again = prepare(directory);
		expect(names()).toEqual(before.map(([name]) => name));
		expect(again).toEqual(first);
		for (const [name, bytes] of before) {
			if (bytes)
				expect(readFileSync(join(directory, name)).toString('base64'), name).toBe(bytes);
		}
		expect(names().filter((name) => name.endsWith('.br.br'))).toEqual([]);
	});

	it('is counted: what the files are, and what each way of compressing makes of them', () => {
		const report = prepare(directory);
		expect(report.raw).toBeGreaterThan(report.gzip);
		expect(report.gzip).toBeGreaterThan(report.brotli);
		expect(report.files).toBe(5);
	});
});

describe('the check of what was prepared', () => {
	it('finds nothing wrong with what prepare made', () => {
		prepare(directory);
		expect(check(directory)).toEqual([]);
	});

	it('finds a brotli that no longer says what its file says (a file changed after it was made)', () => {
		prepare(directory);
		writeFileSync(join(directory, '_app', 'app.js'), code('changed'));
		expect(check(directory).join(' ')).toMatch(/app\.js\.br.*does not decode to/);
	});

	it('finds a brotli with no file beside it', () => {
		prepare(directory);
		rmSync(join(directory, '_app', 'engine.wasm'));
		expect(check(directory).join(' ')).toMatch(/engine\.wasm\.br.*no file beside it/);
	});

	it('finds a brotli that is not brotli at all', () => {
		prepare(directory);
		writeFileSync(join(directory, 'index.html.br'), 'plain text');
		expect(check(directory).join(' ')).toMatch(/index\.html\.br.*does not decode to/);
	});

	it('finds a file that shrinks well and was left without one', () => {
		prepare(directory);
		rmSync(join(directory, '_app', 'app.js.br'));
		expect(check(directory).join(' ')).toMatch(/app\.js.*no brotli/);
	});

	it('does not ask for one for what does not shrink, or is too small, or is not code', () => {
		prepare(directory);
		expect(check(directory)).toEqual([]);
		// The check also leaves the three skipped files alone.
		expect(
			brotliCompressSync(noise(), { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }).length
		).toBeGreaterThan(noise().length * 0.95);
	});
});
