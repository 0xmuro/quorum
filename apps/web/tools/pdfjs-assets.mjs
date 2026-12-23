// SPDX-License-Identifier: AGPL-3.0-only
// Copies pdf.js runtime assets into the build: standard PDF fonts (Foxit from PDFium, BSD), Adobe
// character maps and JPEG 2000, JBIG2 and colour profile decoders (WebAssembly). Not Liberation
// fonts (GPL-2.0 with font exception, against the licence policy) nor QuickJS (PDF scripts never
// run).
//
// node tools/pdfjs-assets.mjs build
import { cpSync, mkdirSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

/** Whether a file of a pdf.js folder is included. @param {string} folder @param {string} name */
export function wanted(folder, name) {
	switch (folder) {
		case 'standard_fonts':
			return name.startsWith('Foxit') || name === 'LICENSE_FOXIT';
		case 'cmaps':
			return name.endsWith('.bcmap') || name === 'LICENSE';
		case 'wasm':
			return [
				'openjpeg.wasm',
				'jbig2.wasm',
				'qcms_bg.wasm',
				'LICENSE_OPENJPEG',
				'LICENSE_JBIG2',
				'LICENSE_QCMS'
			].includes(name);
		default:
			return false;
	}
}

/**
 * Copies wanted files from `from` (the package) to `out`; returns the count. @param {string}
 * from @param {string} out
 */
export function copyAssets(from, out) {
	let files = 0;
	for (const folder of ['standard_fonts', 'cmaps', 'wasm']) {
		mkdirSync(join(out, folder), { recursive: true });
		for (const name of readdirSync(join(from, folder))) {
			if (!wanted(folder, name)) continue;
			cpSync(join(from, folder, name), join(out, folder, name));
			files += 1;
		}
	}
	return files;
}

if (import.meta.url === `file://${process.argv[1]}`) {
	const out = join(process.argv[2] ?? 'build', 'pdfjs');
	const files = copyAssets(join('node_modules', 'pdfjs-dist'), out);
	console.log(`pdfjs assets: ${files} files in ${out}`);
}
