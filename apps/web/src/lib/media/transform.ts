// SPDX-License-Identifier: AGPL-3.0-only

// One encoded frame through the room keys (crates/quorum-wasm-room).

import type { Media } from '#lib/core/room-pkg/quorum_room.js';

export interface EncodedFrame {
	data: ArrayBuffer;
}

/** Seals and opens frames: the worker's room. */
export interface FrameKeys {
	reserve(len: number): number;
	seal(media: Media, len: number): number;
	open(now: number, media: Media, len: number): number;
}

/**
 * Seals or opens `frame` in place. On `false` the frame must be dropped: it is never
 * passed unprotected or unverified.
 */
export function transformFrame(
	keys: FrameKeys,
	memory: WebAssembly.Memory,
	side: 'send' | 'receive',
	media: Media,
	frame: EncodedFrame,
	now: number
): boolean {
	const length = frame.data.byteLength;
	try {
		const at = keys.reserve(length);
		// Views of module memory are created after each call that may grow it.
		new Uint8Array(memory.buffer, at, length).set(new Uint8Array(frame.data));
		const result = side === 'send' ? keys.seal(media, length) : keys.open(now, media, length);
		frame.data = memory.buffer.slice(at, at + result);
		return true;
	} catch {
		return false;
	}
}
