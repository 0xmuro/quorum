// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { externalizeBoot, markupProblems } from '../../../tools/externalize-boot.mjs';

const START = `
				{
					__sveltekit_abc = {
						base: "",
						version: "1"
					};

					const element = document.currentScript.parentElement;

					import("/_app/immutable/entry/start.X.js").then(async (kit) => {
						kit.init(__sveltekit_abc);
						const app = await import("/_app/immutable/entry/app.Y.js");
						kit.start(app, element);
					});
				}
			`;
/** @param {string} inside */
const page = (inside) => `<!doctype html>
<html><head><link href="/_app/x.js" rel="modulepreload"></head>
<body><div class="app">${inside}</div></body></html>`;

describe('the start script moved out of the page', () => {
	it('is the same text in a file, and the page names the file', () => {
		const { html, file } = externalizeBoot(page(`<script>${START}</script>`));
		expect(file.name).toMatch(/^boot\.[0-9a-f]{8}\.js$/);
		expect(file.text).toContain('document.currentScript.parentElement');
		expect(file.text.trim()).toBe(START.trim());
		expect(html).toContain(`<script src="/_app/immutable/${file.name}"></script>`);
		expect(markupProblems(html)).toEqual([]);
	});

	it('has a name that follows its text, so that a changed script is a new file', () => {
		const first = externalizeBoot(page(`<script>${START}</script>`)).file.name;
		const again = externalizeBoot(page(`<script>${START}</script>`)).file.name;
		const other = externalizeBoot(
			page(`<script>${START.replace('base: ""', 'base: "/q"')}</script>`)
		).file.name;
		expect(again).toBe(first);
		expect(other).not.toBe(first);
	});

	it('refuses a page that is not what SvelteKit builds, instead of leaving or mistaking a script', () => {
		expect(() => externalizeBoot(page(''))).toThrow(/found 0/);
		expect(() =>
			externalizeBoot(page(`<script>${START}</script><script>${START}</script>`))
		).toThrow(/found 2/);
		expect(() => externalizeBoot(page('<script type="module">1</script>'))).toThrow(
			/attributes/
		);
		expect(() => externalizeBoot(page('<script>alert(1)</script>'))).toThrow(
			/not the start script/
		);
	});

	it('refuses a page that keeps other markup the policy would forbid', () => {
		const withStyle = page(`<script>${START}</script>`).replace(
			'class="app"',
			'style="display: contents"'
		);
		expect(() => externalizeBoot(withStyle)).toThrow(/style attribute/);
		const withHandler = page(`<script>${START}</script><button onclick="x()">`);
		expect(() => externalizeBoot(withHandler)).toThrow(/event handler/);
	});
});

describe('what the policy forbids in the markup', () => {
	it('is found, one kind at a time', () => {
		expect(markupProblems('<p>plain</p><script src="/a.js"></script>')).toEqual([]);
		expect(markupProblems('<script>1</script>')).toEqual(['an inline <script>']);
		expect(markupProblems('<style>a{}</style>')).toEqual(['an inline <style>']);
		expect(markupProblems('<i style="x:y"></i>')).toEqual(['a style attribute']);
		expect(markupProblems('<i onload="x"></i>')).toEqual(['an event handler attribute']);
		expect(markupProblems('<a href="javascript:x()">')).toEqual(['a javascript: address']);
	});
});
