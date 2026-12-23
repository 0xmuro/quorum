// SPDX-License-Identifier: AGPL-3.0-only

// Microphone level as lit blocks, computed from samples; sound.ts reads them.

/** Levels below this dBFS count as silence. */
const FLOOR_DB = -60;

/** Loudness of a sample block, 0 to 1, by RMS on a decibel scale. */
export function levelOf(samples: Iterable<number>): number {
	let sum = 0;
	let count = 0;
	for (const sample of samples) {
		if (!Number.isFinite(sample)) continue;
		sum += sample * sample;
		count += 1;
	}
	if (count === 0 || sum === 0) return 0;
	const db = 10 * Math.log10(sum / count);
	return Math.min(1, Math.max(0, (db - FLOOR_DB) / -FLOOR_DB));
}

/** Number of lit blocks for a level. */
export function litBlocks(level: number, blocks: number): number {
	if (!Number.isFinite(level)) return 0;
	return Math.round(Math.min(1, Math.max(0, level)) * blocks);
}

/** Shown level: rises at once and falls gradually, so speech does not flicker. */
export function follow(shown: number, level: number, fall = 0.05): number {
	return Math.max(level, shown - fall, 0);
}
