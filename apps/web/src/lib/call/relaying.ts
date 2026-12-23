// SPDX-License-Identifier: AGPL-3.0-only

// The user's choice to use only the server's relay, hiding this browser's addresses from the other
// member. Stored per browser for all rooms; holds no room and no secret.

type Kept = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

const KEY = 'quorum.relayOnly';

export function relayOnly(storage?: Kept): boolean {
	try {
		return (storage ?? localStorage).getItem(KEY) === '1';
	} catch {
		return false;
	}
}

/**
 * Whether a remote candidate is usable by a `relayOnly` connection. Such a connection has only
 * relay addresses and the deployment's relay sends only to itself, so other pairs fail at
 * once; if they are all there is, the browser fails the connection before the remote relay
 * candidates arrive. The empty end-of-candidates marker passes.
 */
export function usable(candidate: string, relayOnly: boolean): boolean {
	return !relayOnly || candidate === '' || / typ relay\b/.test(candidate);
}

export function keepRelayOnly(wanted: boolean, storage?: Kept): void {
	try {
		if (wanted) (storage ?? localStorage).setItem(KEY, '1');
		else (storage ?? localStorage).removeItem(KEY);
	} catch {
		// Without storage the choice ends with the page.
	}
}
