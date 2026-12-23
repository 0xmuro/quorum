// SPDX-License-Identifier: AGPL-3.0-only

import { defineConfig } from 'vitest/config';
import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';

/**
 * Proxies the room socket, Welcomes and the relay join (`/relay/<relay>/join`, one relay in
 * development).
 */
function controlPlane() {
	return {
		'/socket': { target: 'ws://127.0.0.1:4000', ws: true },
		'/rooms/': { target: 'http://127.0.0.1:4000' },
		'/relay/': {
			target: 'http://127.0.0.1:8480',
			rewrite: (path: string) => path.replace(/^\/relay\/[0-9a-f]{32}/, '')
		}
	};
}

export default defineConfig({
	plugins: [
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except libraries. Can be removed in Svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			// Single-page app: quorum-edge answers every client route with index.html.
			adapter: adapter({ fallback: 'index.html' })
		})
	],
	// In development the control plane runs beside Vite (`mix phx.server` in control/); in production
	// both share one origin.
	server: { proxy: controlPlane() },
	preview: { proxy: controlPlane() },
	worker: { format: 'es' },
	test: {
		expect: { requireAssertions: true },
		projects: [
			{
				extends: './vite.config.ts',
				test: {
					name: 'server',
					environment: 'node',
					include: ['src/**/*.{test,spec}.{js,ts}'],
					exclude: ['src/**/*.svelte.{test,spec}.{js,ts}']
				}
			}
		]
	}
});
