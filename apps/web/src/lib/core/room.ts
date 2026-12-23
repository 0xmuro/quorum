// SPDX-License-Identifier: AGPL-3.0-only

// The room worker module (crates/quorum-wasm-room): MLS and media keys, loaded only by the worker.
// `room-pkg/` is built by scripts/build-wasm.sh.

import init from './room-pkg/quorum_room.js';

let loading: Promise<WebAssembly.Memory> | undefined;

/** Loads the module and resolves to its memory; a failed load may be retried. */
export function loadRoom(): Promise<WebAssembly.Memory> {
	loading ??= init().then(
		(module) => module.memory,
		(error: unknown) => {
			loading = undefined;
			throw error;
		}
	);
	return loading;
}
