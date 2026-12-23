// SPDX-License-Identifier: AGPL-3.0-only

// Loads the built modules in Node for tests.

import { readFileSync } from 'node:fs';
import { initSync } from './pkg/quorum.js';
import { initSync as initRoomSync } from './room-pkg/quorum_room.js';

export function loadCoreForTests(): WebAssembly.Memory {
	const bytes = readFileSync(new URL('./pkg/quorum_bg.wasm', import.meta.url));
	return initSync({ module: bytes }).memory;
}

export function loadRoomForTests(): WebAssembly.Memory {
	const bytes = readFileSync(new URL('./room-pkg/quorum_room_bg.wasm', import.meta.url));
	return initRoomSync({ module: bytes }).memory;
}
