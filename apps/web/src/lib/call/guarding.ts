// SPDX-License-Identifier: AGPL-3.0-only

// Nothing is described, locally or remotely, until the media worker reports every end of the
// connection connected and ready. A set transform is not enough: Safari 27 passes frames while the
// worker loads, and for good if it never does.

export class Guarding {
	#waiting: number;
	readonly #outcome: Promise<boolean>;
	#settle: (guarded: boolean) => void = () => undefined;

	/** For a connection with `ends` transformed ends. */
	constructor(ends: number) {
		this.#waiting = ends;
		this.#outcome = new Promise((resolve) => (this.#settle = resolve));
		if (ends <= 0) this.#settle(false);
	}

	/** The worker reported one end. */
	heard(): void {
		this.#waiting -= 1;
		if (this.#waiting === 0) this.#settle(true);
	}

	/** The connection is gone or will never be guarded. */
	abandon(): void {
		this.#settle(false);
	}

	/** Resolves once all ends are guarded; throws if they never will be. */
	async ready(): Promise<void> {
		if (!(await this.#outcome)) throw new Error('the connection is not guarded');
	}
}
