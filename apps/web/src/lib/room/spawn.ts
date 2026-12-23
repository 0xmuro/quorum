// SPDX-License-Identifier: AGPL-3.0-only

import { trustedScriptUrl } from '#lib/trusted.ts';
// The bundler builds the worker and gives its URL string, which Trusted Types must wrap before use.
import workerUrl from './worker.ts?worker&url';

/** A new room worker. */
export function spawnRoomWorker(): Worker {
	return new Worker(trustedScriptUrl(workerUrl), { type: 'module' });
}
