// SPDX-License-Identifier: AGPL-3.0-only

// What of the other member may play. A track plays only after the worker opened a frame of its
// kind: a browser may pass frames around a transform (Chrome does for one set after first use), so
// this fails closed.
//
// A second line of defence only; after the proof, the rule of rtc.ts that a set transform is never
// removed holds.

import type { Kind } from '#lib/room/messages.ts';

export class Playback<Track> {
	readonly #tracks = new Map<Kind, Track>();
	readonly #proved = new Set<Kind>();

	/** A remote track arrived. */
	arrived(kind: Kind, track: Track): void {
		this.#tracks.set(kind, track);
	}

	/** The worker opened a frame of this kind. */
	opened(kind: Kind): void {
		this.#proved.add(kind);
	}

	get playable(): Track[] {
		return [...this.#tracks]
			.filter(([kind]) => this.#proved.has(kind))
			.map(([, track]) => track);
	}
}
