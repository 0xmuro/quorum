// SPDX-License-Identifier: AGPL-3.0-only

// Picture layers and what page and relay say about them. The page sends its camera in three
// simulcast layers (quarter, half, full), and the relay gives each viewer the layer that fits its
// bandwidth and tile size. On the data channel the page says how much of each slot it wants; the
// relay says what each slot carries, which are paused for bandwidth, and which own layers are
// wanted.
//
// The channel is outside frame encryption: the relay learns tile sizes and visibility, and its
// messages can at most make the page send less, never open a frame.

/** Channel label the relay listens on. */
export const VIEW_LABEL = 'quorum-view';
const VERSION = 2;
const PAUSED = 0xff;

/** Picture layers, lowest first, by the relay's rids. */
export const LAYERS = [
	{ rid: 'l', scaleResolutionDownBy: 4, maxBitrate: 150_000 },
	{ rid: 'm', scaleResolutionDownBy: 2, maxBitrate: 500_000 },
	{ rid: 'h', scaleResolutionDownBy: 1, maxBitrate: 1_500_000 }
] as const;

/** Camera constraints: three layers need 720 lines. */
export const CAMERA = { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } };

/** Layer heights of a 720-line camera. */
const HEIGHTS = [180, 360, 720];

/**
 * Highest layer (from 1) a tile needs for its CSS height and pixel ratio; 0 if off screen. A
 * layer of at least three quarters of the height suffices.
 */
export function capFor(height: number, scale: number, shown: boolean): number {
	if (!shown || !(height > 0)) return 0;
	const needed = height * (scale > 0 ? scale : 1);
	const at = HEIGHTS.findIndex((h) => h >= needed * 0.75);
	return at === -1 ? LAYERS.length : at + 1;
}

/** Message of wanted slots: version, count, wishes. */
export function wantsMessage(
	caps: readonly number[],
	screen: number | null = null
): Uint8Array<ArrayBuffer> {
	const clamp = (cap: number) => Math.max(0, Math.min(LAYERS.length, Math.trunc(cap) || 0));
	// Slot whose sender's screen the screen line should carry, or none.
	const named =
		screen !== null && Number.isInteger(screen) && screen >= 0 && screen < caps.length
			? screen
			: NO_SCREEN;
	return Uint8Array.from([VERSION, caps.length, ...caps.map(clamp), named]);
}

/** "No screen" byte. */
const NO_SCREEN = 0xff;

/** What a slot carries, per the relay. */
export type Carried = 'nothing' | 'paused' | 0 | 1 | 2;

export interface Told {
	/** Bit `i` set: somebody wants own layer `i`. */
	wanted: number;
	carried: Carried[];
	/** What the screen line carries. */
	screen: Carried;
}

/** Parses the relay's message; `null` if malformed. */
export function readTold(data: ArrayBuffer | Uint8Array): Told | null {
	const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
	if (bytes.length < 4 || bytes[0] !== VERSION || bytes[2] !== bytes.length - 4) return null;
	const read = (byte: number): Carried | null => {
		if (byte === 0) return 'nothing';
		if (byte === PAUSED) return 'paused';
		if (byte <= LAYERS.length) return (byte - 1) as 0 | 1 | 2;
		return null;
	};
	const carried: Carried[] = [];
	for (const byte of bytes.subarray(3, bytes.length - 1)) {
		const one = read(byte);
		if (one === null) return null;
		carried.push(one);
	}
	const screen = read(bytes[bytes.length - 1]);
	if (screen === null || (screen !== 'nothing' && screen !== 'paused' && screen !== 0))
		return null;
	return { wanted: bytes[1], carried, screen };
}

/**
 * Own layers to send: always the lowest so newcomers see a picture at once, others only while
 * wanted.
 */
export function activeLayers(wanted: number): boolean[] {
	return LAYERS.map((_, at) => at === 0 || (wanted & (1 << at)) !== 0);
}

/** How long a removed tile still counts, so a redrawn tile changes nothing. */
export const FORGET_MS = 1_000;

/** Wanted layers per sender leaf, read by the relay connection. */
export class Wants {
	readonly #caps = new Map<number, number>();
	readonly #listeners = new Set<() => void>();
	/** Removed tiles, forgotten after a delay unless redrawn. */
	readonly #leaving = new Map<number, ReturnType<typeof setTimeout>>();
	#hidden = false;
	#screen: number | null = null;

	/** Leaf whose screen is wanted (the presenter); `null` if none or the page is hidden. */
	get screen(): number | null {
		return this.#hidden ? null : this.#screen;
	}

	/** Sets the presenter. */
	present(sender: number | null): void {
		if (this.#screen === sender) return;
		this.#screen = sender;
		this.#changed();
	}

	/** The tile of `sender` needs layers up to `cap` (see {@link capFor}). */
	set(sender: number, cap: number): void {
		const leaving = this.#leaving.get(sender);
		if (leaving !== undefined) {
			clearTimeout(leaving);
			this.#leaving.delete(sender);
		}
		if (this.#caps.get(sender) === cap) return;
		this.#caps.set(sender, cap);
		this.#changed();
	}

	/** Removes the tile of `sender` after {@link FORGET_MS}, unless it returns. */
	forget(sender: number): void {
		if (this.#leaving.has(sender) || !this.#caps.has(sender)) return;
		this.#leaving.set(
			sender,
			setTimeout(() => {
				this.#leaving.delete(sender);
				if (this.#caps.delete(sender)) this.#changed();
			}, FORGET_MS)
		);
	}

	/** A hidden page wants no pictures. */
	hide(hidden: boolean): void {
		if (this.#hidden === hidden) return;
		this.#hidden = hidden;
		this.#changed();
	}

	/** Wanted layers of a sender; all if its tile is not drawn yet. */
	of(sender: number | undefined): number {
		if (this.#hidden) return 0;
		return (sender === undefined ? undefined : this.#caps.get(sender)) ?? LAYERS.length;
	}

	listen(changed: () => void): () => void {
		this.#listeners.add(changed);
		return () => this.#listeners.delete(changed);
	}

	#changed(): void {
		for (const listener of this.#listeners) listener();
	}
}
