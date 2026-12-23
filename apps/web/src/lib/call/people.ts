// SPDX-License-Identifier: AGPL-3.0-only

// People on the stage of a relayed call: one per sender whose frames opened, with its group name
// and playable media. Streams are kept while their tracks are unchanged, to avoid flicker.

import type { Seat } from '#lib/room/messages.ts';
import type { Tile } from './slots.ts';

export interface Person<Stream> {
	/** Leaf named by its frames. */
	sender: number;
	/** Server number, for removal; `null` if unknown. */
	member: number | null;
	name: string;
	stream: Stream;
	/** Whether a picture is shown (a blank one is sent with the camera off). */
	picture: boolean;
	/** The relay paused its video for this slow connection. */
	paused: boolean;
}

export class People<Track, Stream> {
	readonly #kept = new Map<
		number,
		{ audio: Track | null; video: Track | null; stream: Stream }
	>();
	readonly #make: (tracks: Track[]) => Stream;

	constructor(make: (tracks: Track[]) => Stream) {
		this.#make = make;
	}

	/** People by frame leaf, without this member. */
	list(tiles: readonly Tile<Track>[], roster: readonly Seat[]): Person<Stream>[] {
		const people: Person<Stream>[] = [];
		const seen = new Set<number>();
		for (const tile of tiles) {
			const seat = roster.find((one) => one.leaf === tile.sender);
			// Own frames are never played, and an unknown leaf is nobody.
			if (!seat || seat.own) continue;
			seen.add(tile.sender);
			const kept = this.#kept.get(tile.sender);
			let stream: Stream;
			if (kept && kept.audio === tile.audio && kept.video === tile.video)
				stream = kept.stream;
			else {
				stream = this.#make([tile.audio, tile.video].filter((track) => track !== null));
				this.#kept.set(tile.sender, { audio: tile.audio, video: tile.video, stream });
			}
			people.push({
				sender: tile.sender,
				member: seat.member,
				name: seat.name,
				stream,
				picture: tile.video !== null && !tile.paused,
				paused: tile.paused
			});
		}
		for (const sender of this.#kept.keys()) if (!seen.has(sender)) this.#kept.delete(sender);
		return people;
	}
}
