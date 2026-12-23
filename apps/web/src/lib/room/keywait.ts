// SPDX-License-Identifier: AGPL-3.0-only

/**
 * A received frame without its key waits for the next epoch.
 *
 * A sender switches keys when the delivery service accepts a commit; receivers only once it
 * reaches and is applied by them, possibly after the first new frames. Such frames wait and
 * later ones queue behind, so none is lost, no key frame is needed and nothing is sent under a
 * removed member's key.
 *
 * A frame whose key never comes waits once per key set; further frames of that end are then
 * dropped at once until the keys change, so such a sender cannot stall an end.
 */
export class KeyWait {
	#version = 0;
	#changed: () => void = () => undefined;
	#next = new Promise<void>((resolve) => (this.#changed = resolve));

	constructor(
		/** Maximum wait for new keys. */
		readonly waitMs: number,
		private readonly after: (ms: number, run: () => void) => void = (ms, run) =>
			void setTimeout(run, ms)
	) {}

	/** An epoch's keys were installed. */
	changed(): void {
		this.#version += 1;
		const changed = this.#changed;
		this.#next = new Promise<void>((resolve) => (this.#changed = resolve));
		changed();
	}

	/** An end's memory of keys it waited for in vain. */
	end(): KeyWaitEnd {
		return { waitedInVain: -1 };
	}

	/**
	 * Opens a frame with `attempt`; if its key is `lacked`, waits once for new keys and retries.
	 * Returns `opened`, `waited` or `dropped`.
	 */
	async open(
		end: KeyWaitEnd,
		attempt: () => boolean,
		lacked: () => boolean
	): Promise<'opened' | 'waited' | 'dropped'> {
		// Before the wait everything runs in one worker task, so keys cannot change.
		const version = this.#version;
		if (attempt()) return 'opened';
		if (!lacked() || end.waitedInVain === version) return 'dropped';
		const came = await this.#within();
		if (came && attempt()) return 'waited';
		end.waitedInVain = this.#version;
		return 'dropped';
	}

	#within(): Promise<boolean> {
		return Promise.race([
			this.#next.then(() => true),
			new Promise<boolean>((resolve) => this.after(this.waitMs, () => resolve(false)))
		]);
	}
}

export interface KeyWaitEnd {
	waitedInVain: number;
}
