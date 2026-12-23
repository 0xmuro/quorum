// SPDX-License-Identifier: AGPL-3.0-only

// Invitation secrets arrive in the room URL fragment. They are moved to memory and removed from the
// address before anything else reads it, or the router would keep them in history. Nothing is
// stored.

const ROOM_PATH = /\/r\/([^/]+)\/?$/;

const fragments = new Map<string, string>();

/** Keeps a room's invitation for the tab's life. */
export function remember(room: string, fragment: string): void {
	fragments.set(room, fragment);
}

/** This tab's invitation for `room`, or empty; unchecked. */
export function recall(room: string): string {
	return fragments.get(room) ?? '';
}

export interface Address {
	pathname: string;
	search: string;
	hash: string;
}

/** Whether `address` is a room URL with a fragment. */
export function carriesInvitation(address: Address): boolean {
	return address.hash !== '' && ROOM_PATH.test(address.pathname);
}

/**
 * Extracts the invitation from a pasted link, which stays out of the visit log. Only links of
 * this server, so another server's pass is never shown here.
 */
export function takePasted(text: string, origin: string): { room: string } | 'foreign' | null {
	let link: URL;
	try {
		link = new URL(text.trim(), origin);
	} catch {
		return null;
	}
	if (link.origin !== origin) return 'foreign';
	const room = ROOM_PATH.exec(link.pathname)?.[1];
	if (room === undefined || link.hash === '') return null;
	remember(room, link.hash);
	return { room };
}

/** Takes the fragment of a room URL and has `replace` rewrite the history entry without it. */
export function takeInvitation(address: Address, replace: (url: string) => void): boolean {
	const room = ROOM_PATH.exec(address.pathname)?.[1];
	if (room === undefined || address.hash === '') return false;
	remember(room, address.hash);
	replace(address.pathname + address.search);
	return true;
}
