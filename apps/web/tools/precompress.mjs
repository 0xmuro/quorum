// SPDX-License-Identifier: AGPL-3.0-only

// Writes a brotli file next to every compressible build file for quorum-edge to serve. Brotli 11 is
// 22-27 % smaller than gzip -9 here; done once at build time with Node's compressor.
//
// node tools/precompress.mjs build             writes the files and reports sizes node
// tools/precompress.mjs --check build     checks the pairs only

import { brotliCompressSync, brotliDecompressSync, constants, gzipSync } from 'node:zlib';
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** Compressible kinds. Images, fonts and `.br` are already compressed. */
const EXTENSIONS = new Set(['.js', '.mjs', '.css', '.html', '.json', '.svg', '.txt', '.wasm']);
/** Smaller files are not worth a variant. */
const MIN_BYTES = 256;
/** A brotli is kept only if it is at least this much smaller. */
const MAX_RATIO = 0.95;

/**
 * Deterministic brotli.
 *
 * @param {Uint8Array} bytes @returns {Buffer}
 */
export function compress(bytes) {
	return brotliCompressSync(bytes, {
		params: {
			[constants.BROTLI_PARAM_QUALITY]: 11,
			[constants.BROTLI_PARAM_SIZE_HINT]: bytes.length
		}
	});
}

/** @param {string} name */
const extensionOf = (name) => name.slice(name.lastIndexOf('.'));

/**
 * All files under `directory`, as relative paths.
 *
 * @param {string} directory @returns {string[]}
 */
function walk(directory) {
	return readdirSync(directory, { recursive: true })
		.map(String)
		.filter((name) => statSync(join(directory, name)).isFile())
		.sort();
}

/**
 * Whether a file gets a brotli: compressible and not too small.
 *
 * @param {string} name @param {number} size
 */
const eligible = (name, size) => EXTENSIONS.has(extensionOf(name)) && size >= MIN_BYTES;

/**
 * Writes the brotli files.
 *
 * @param {string} directory the build @returns {{ files: number, written: number, raw: number,
 * gzip: number, brotli: number }} eligible files and their raw, gzip -9 and brotli totals
 * (files kept uncompressed count as raw)
 */
export function prepare(directory) {
	const total = { files: 0, written: 0, raw: 0, gzip: 0, brotli: 0 };
	for (const name of walk(directory)) {
		const bytes = readFileSync(join(directory, name));
		if (!eligible(name, bytes.length)) continue;
		const packed = compress(bytes);
		total.files += 1;
		total.raw += bytes.length;
		total.gzip += Math.min(bytes.length, gzipSync(bytes, { level: 9 }).length);
		if (packed.length <= bytes.length * MAX_RATIO) {
			writeFileSync(join(directory, `${name}.br`), packed);
			total.written += 1;
			total.brotli += packed.length;
		} else {
			total.brotli += bytes.length;
		}
	}
	return total;
}

/**
 * Finds broken pairs in `directory`: a brotli that does not decode to its file, an orphan
 * brotli, or a compressible file without one. A stale pair would serve old bytes to brotli
 * clients.
 *
 * @param {string} directory the build @returns {string[]} findings, empty if none
 */
export function check(directory) {
	const problems = [];
	const names = walk(directory);
	const present = new Set(names);
	for (const name of names) {
		if (name.endsWith('.br')) {
			const original = name.slice(0, -3);
			if (!present.has(original)) {
				problems.push(`${name}: no file beside it`);
				continue;
			}
			let decoded;
			try {
				decoded = brotliDecompressSync(readFileSync(join(directory, name)));
			} catch {
				decoded = null;
			}
			if (!decoded || !decoded.equals(readFileSync(join(directory, original)))) {
				problems.push(`${name}: does not decode to ${original}`);
			}
		} else {
			const bytes = readFileSync(join(directory, name));
			if (eligible(name, bytes.length) && !present.has(`${name}.br`)) {
				if (compress(bytes).length <= bytes.length * MAX_RATIO) {
					problems.push(`${name}: shrinks well and has no brotli beside it`);
				}
			}
		}
	}
	return problems;
}

/** @param {number} bytes */
const kilobytes = (bytes) => `${(bytes / 1024).toFixed(1)} KiB`;

if (import.meta.url === `file://${process.argv[1]}`) {
	const checking = process.argv[2] === '--check';
	const directory = process.argv[checking ? 3 : 2];
	if (!directory) {
		console.error('usage: node tools/precompress.mjs [--check] <build directory>');
		process.exit(2);
	}
	if (!existsSync(join(directory, 'index.html'))) {
		console.error(`precompress: ${directory} is not a build (no index.html)`);
		process.exit(2);
	}
	if (checking) {
		const problems = check(directory);
		for (const problem of problems) console.error(`precompress: ${problem}`);
		if (problems.length > 0) process.exit(1);
		console.log('precompress: every brotli decodes to its file, and none is missing');
	} else {
		const report = prepare(directory);
		console.log(
			`precompress: ${report.written} of ${report.files} files shrink enough; together ` +
				`${kilobytes(report.raw)} raw, ${kilobytes(report.gzip)} gzip -9, ${kilobytes(report.brotli)} brotli`
		);
	}
}
