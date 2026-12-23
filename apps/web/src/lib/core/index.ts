// SPDX-License-Identifier: AGPL-3.0-only

// The Rust core as WebAssembly (crates/quorum-wasm), loaded once per realm. `pkg/` is built by
// scripts/build-wasm.sh.

import init from './pkg/quorum.js';

let loading: Promise<WebAssembly.Memory> | undefined;

/** Loads the module and resolves to its memory; a failed load may be retried. */
export function loadCore(): Promise<WebAssembly.Memory> {
	loading ??= init().then(
		(module) => module.memory,
		(error: unknown) => {
			loading = undefined;
			throw error;
		}
	);
	return loading;
}
