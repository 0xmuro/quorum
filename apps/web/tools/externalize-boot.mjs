// SPDX-License-Identifier: AGPL-3.0-only

// Moves SvelteKit's inline start script of `index.html` into a file, so the page needs neither
// `'unsafe-inline'` nor a per-build hash. The bytes are unchanged:
// `document.currentScript.parentElement` works for a classic script file.
//
// node tools/externalize-boot.mjs build        rewrites build/index.html and adds the file

import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const INLINE_SCRIPT = /<script(?![^>]*\bsrc=)([^>]*)>([\s\S]*?)<\/script>/g;
const DIRECTORY = '_app/immutable';

/**
 * What the `quorum-edge` policy requires: no inline script, style or event handler.
 *
 * @param {string} html @returns {string[]} findings, empty if none
 */
export function markupProblems(html) {
	const problems = [];
	if (/<script(?![^>]*\bsrc=)[^>]*>/i.test(html)) problems.push('an inline <script>');
	if (/<style[\s>]/i.test(html)) problems.push('an inline <style>');
	if (/\sstyle\s*=/i.test(html)) problems.push('a style attribute');
	if (/\son[a-z]+\s*=/i.test(html)) problems.push('an event handler attribute');
	if (/href\s*=\s*["']?\s*javascript:/i.test(html)) problems.push('a javascript: address');
	return problems;
}

/**
 * Moves the single inline script out of `html`.
 *
 * @param {string} html the built `index.html` @returns {{ html: string, file: { name: string,
 * text: string } }} @throws {Error} if the page differs from SvelteKit's output, so the build
 * fails instead
 */
export function externalizeBoot(html) {
	const found = [...html.matchAll(INLINE_SCRIPT)];
	if (found.length !== 1) {
		throw new Error(`expected one inline script in the page, found ${found.length}`);
	}
	const [whole, attributes, body] = found[0];
	if (attributes.trim() !== '') {
		throw new Error(
			`the inline script has attributes (${attributes.trim()}): it is not the start script`
		);
	}
	// The expected shape of SvelteKit's single-page start script.
	if (!body.includes('document.currentScript.parentElement') || !body.includes('import(')) {
		throw new Error(
			'the inline script is not the start script of SvelteKit as this tool knows it'
		);
	}
	const text = `${body.replace(/^\n+/, '').replace(/\s+$/, '')}\n`;
	const hash = createHash('sha256').update(text).digest('hex').slice(0, 8);
	const name = `boot.${hash}.js`;
	const replaced = html.replace(whole, `<script src="/${DIRECTORY}/${name}"></script>`);
	const problems = markupProblems(replaced);
	if (problems.length > 0) throw new Error(`the page still has ${problems.join(', ')}`);
	return { html: replaced, file: { name, text } };
}

if (import.meta.url === `file://${process.argv[1]}`) {
	const directory = process.argv[2];
	if (!directory) {
		console.error('usage: node tools/externalize-boot.mjs <build directory>');
		process.exit(2);
	}
	const page = join(directory, 'index.html');
	try {
		const { html, file } = externalizeBoot(readFileSync(page, 'utf8'));
		writeFileSync(join(directory, DIRECTORY, file.name), file.text);
		writeFileSync(page, html);
		console.log(`start script moved to ${DIRECTORY}/${file.name} (${file.text.length} bytes)`);
	} catch (error) {
		console.error(
			`externalize-boot: ${error instanceof Error ? error.message : String(error)}`
		);
		process.exit(1);
	}
}
