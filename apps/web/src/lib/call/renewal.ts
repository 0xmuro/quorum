// SPDX-License-Identifier: AGPL-3.0-only

// A relay stay lasts while the page brings fresh tickets. Only members of the current epoch get
// one, as the room signs the request with the epoch key. A removed member gets none, and the relay
// ends its connection when the last ticket expires.
//
// A new ticket is brought at half the term, with quick retries if none came (epoch moved, channel
// closed), so a member's stay is not cut.

/** Ticket length (crates/quorum-proto, `ticket::LEN`). */
const TICKET_LEN = 160;
/** Offset of the big-endian term in seconds. */
const LIFETIME_AT = 78;
/** First byte of a renewal message (crates/quorum-relay, `view::RENEW`). */
export const RENEW = 0x52;
/** Retry delay. */
export const RETRY_MS = 2_000;

/** Decodes unpadded base64url, or `null`. */
export function ticketBytes(text: string): Uint8Array | null {
	if (!/^[A-Za-z0-9_-]+$/.test(text)) return null;
	const padded = text
		.replace(/-/g, '+')
		.replace(/_/g, '/')
		.padEnd(Math.ceil(text.length / 4) * 4, '=');
	let bytes: Uint8Array;
	try {
		bytes = Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
	} catch {
		return null;
	}
	return bytes.length === TICKET_LEN ? bytes : null;
}

/** Term in seconds. */
export function lifetimeOf(ticket: Uint8Array): number {
	return ((ticket[LIFETIME_AT] ?? 0) << 8) | (ticket[LIFETIME_AT + 1] ?? 0);
}

/** Renewal message: `RENEW` and the ticket. */
export function renewalMessage(ticket: Uint8Array): Uint8Array<ArrayBuffer> {
	const message = new Uint8Array(1 + ticket.length);
	message[0] = RENEW;
	message.set(ticket, 1);
	return message;
}

export interface RenewalParts {
	/** A fresh ticket, or `null`. */
	ticket(): Promise<string | null>;
	/** Sends on the channel; false if it cannot. */
	send(message: Uint8Array<ArrayBuffer>): boolean;
	/** Runs `run` after `ms`; returns a cancel function. */
	after?: (ms: number, run: () => void) => () => void;
}

/**
 * Keeps the stay renewed, starting from the admission ticket, until the returned function is
 * called.
 */
export function renewing(first: string, parts: RenewalParts): () => void {
	const after =
		parts.after ??
		((ms: number, run: () => void) => {
			const timer = setTimeout(run, ms);
			return () => clearTimeout(timer);
		});
	let stopped = false;
	let cancel: () => void = () => undefined;
	const schedule = (ms: number) => {
		if (stopped) return;
		cancel = after(ms, () => void renew());
	};
	const halfOf = (ticket: Uint8Array | null) =>
		ticket ? Math.max(1_000, (lifetimeOf(ticket) * 1_000) / 2) : RETRY_MS;
	const renew = async () => {
		if (stopped) return;
		const text = await parts.ticket().catch(() => null);
		if (stopped) return;
		const ticket = text === null ? null : ticketBytes(text);
		if (ticket && parts.send(renewalMessage(ticket))) schedule(halfOf(ticket));
		else schedule(RETRY_MS);
	};
	schedule(halfOf(ticketBytes(first)));
	return () => {
		stopped = true;
		cancel();
	};
}
