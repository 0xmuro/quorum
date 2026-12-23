// SPDX-License-Identifier: AGPL-3.0-only

// What may be played in a relayed call. The relay connection has an audio and video line per slot.
// A slot does not say who sends: the sender is named by the frame key id the worker reads. So a
// track plays only after the worker opened a frame of it (as in playback.ts) and belongs to that
// sender; a relay that puts a stranger's frames in a slot produces unopenable frames, not a
// misnamed face.

import type { Kind } from '#lib/room/messages.ts';

/** What one sender is seen and heard as. */
export interface Tile<Track> {
	/** Sender's leaf in the group. */
	sender: number;
	audio: Track | null;
	video: Track | null;
	/** Video paused by the relay for bandwidth. */
	paused: boolean;
}

export class Slots<Track> {
	readonly #tracks = new Map<string, Track>();
	/** Sender named by the last opened frame of a line. */
	readonly #senders = new Map<string, number>();
	/** Slots with paused video. */
	readonly #paused = new Set<number>();

	/** A track arrived on a slot line. */
	arrived(slot: number, kind: Kind, track: Track): void {
		this.#tracks.set(this.#key(slot, kind), track);
	}

	/** The worker opened a frame of this line naming `sender`. */
	opened(slot: number, kind: Kind, sender: number): void {
		this.#senders.set(this.#key(slot, kind), sender);
	}

	/** The relay's pause report for a slot. */
	paused(slot: number, paused: boolean): void {
		if (paused) this.#paused.add(slot);
		else this.#paused.delete(slot);
	}

	/** Sender last named in a slot. */
	senderIn(slot: number): number | undefined {
		return (
			this.#senders.get(this.#key(slot, 'video')) ??
			this.#senders.get(this.#key(slot, 'audio'))
		);
	}

	/** Tiles of senders with opened frames, lowest sender first. */
	tiles(): Tile<Track>[] {
		const bySender = new Map<number, Tile<Track>>();
		const lines = [...this.#senders].sort(([a], [b]) => this.#order(a) - this.#order(b));
		for (const [key, sender] of lines) {
			const track = this.#tracks.get(key);
			if (!track) continue;
			const tile = bySender.get(sender) ?? {
				sender,
				audio: null,
				video: null,
				paused: false
			};
			if (key.endsWith(':audio')) tile.audio = track;
			else tile.video = track;
			if (this.#paused.has(this.#order(key))) tile.paused = true;
			bySender.set(sender, tile);
		}
		return [...bySender.values()].sort((a, b) => a.sender - b.sender);
	}

	#key(slot: number, kind: Kind): string {
		return `${slot}:${kind}`;
	}

	#order(key: string): number {
		return Number.parseInt(key, 10);
	}
}
