// SPDX-License-Identifier: AGPL-3.0-only

import { capFor, type Wants } from '#lib/call/view.ts';

/**
 * Attachments reporting each sender's tile size to `wants`, so the relay sends smaller layers
 * for small tiles. One attachment per sender, reused: a new one per render would make the
 * relay see the tile leave and return.
 */
export function measuredTiles(
	wants: () => Wants
): (sender: number) => (tile: HTMLElement) => () => void {
	const attachments = new Map<number, (tile: HTMLElement) => () => void>();
	return (sender) => {
		const kept = attachments.get(sender);
		if (kept) return kept;
		const attach = (tile: HTMLElement) => {
			const told = wants();
			const observer = new ResizeObserver(([entry]) => {
				if (entry)
					told.set(sender, capFor(entry.contentRect.height, devicePixelRatio, true));
			});
			observer.observe(tile);
			return () => {
				observer.disconnect();
				told.forget(sender);
			};
		};
		attachments.set(sender, attach);
		return attach;
	};
}
