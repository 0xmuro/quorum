// SPDX-License-Identifier: AGPL-3.0-only
import { describe, expect, it } from 'vitest';

import { lifetimeOf, renewalMessage, renewing, RENEW, RETRY_MS, ticketBytes } from './renewal.ts';

/** A ticket text with a `lifetime` term; other fields do not matter to the page. */
function ticket(lifetime: number, mark = 0): string {
	const bytes = new Uint8Array(160).fill(mark);
	bytes[78] = lifetime >> 8;
	bytes[79] = lifetime & 0xff;
	return btoa(String.fromCharCode(...bytes))
		.replace(/\+/g, '-')
		.replace(/\//g, '_')
		.replace(/=+$/, '');
}

function clock() {
	let now = 0;
	const timers: { at: number; run: () => void; on: boolean }[] = [];
	return {
		after: (ms: number, run: () => void) => {
			const timer = { at: now + ms, run, on: true };
			timers.push(timer);
			return () => {
				timer.on = false;
			};
		},
		async pass(ms: number) {
			const end = now + ms;
			for (;;) {
				const next = timers
					.filter((t) => t.on && t.at <= end)
					.sort((a, b) => a.at - b.at)[0];
				if (!next) break;
				next.on = false;
				now = next.at;
				next.run();
				for (let i = 0; i < 5; i += 1) await Promise.resolve();
			}
			now = end;
		}
	};
}

describe('renewal of the stay at the relay', () => {
	it('reads the term of a ticket and puts it in the message the relay takes', () => {
		const bytes = ticketBytes(ticket(30, 7));
		expect(bytes).toHaveLength(160);
		expect(lifetimeOf(bytes ?? new Uint8Array())).toBe(30);
		const message = renewalMessage(bytes ?? new Uint8Array());
		expect(message[0]).toBe(RENEW);
		expect(message.subarray(1)).toEqual(bytes);
		expect(ticketBytes('short')).toBeNull();
		expect(ticketBytes('not base64!')).toBeNull();
	});

	it('brings a fresh ticket at half the term of the last, and again after it', async () => {
		const time = clock();
		const sent: Uint8Array[] = [];
		let asked = 0;
		const stop = renewing(ticket(30), {
			ticket: () => Promise.resolve(ticket(20, (asked += 1))),
			send: (message) => (sent.push(message), true),
			after: time.after
		});
		await time.pass(14_999);
		expect(asked).toBe(0);
		await time.pass(1);
		expect(asked).toBe(1);
		expect(sent).toHaveLength(1);
		expect(sent[0][1]).toBe(1);
		// Next at half the new term: ten seconds.
		await time.pass(10_000);
		expect(asked).toBe(2);
		stop();
		await time.pass(60_000);
		expect(asked).toBe(2);
	});

	it('tries again soon when it got no ticket or could not send it', async () => {
		const time = clock();
		const answers: (string | null)[] = [null, ticket(30), ticket(30)];
		const sends = [false, true];
		let asked = 0;
		renewing(ticket(4), {
			ticket: () => Promise.resolve(answers[asked++] ?? null),
			send: () => sends.shift() ?? true,
			after: time.after
		});
		await time.pass(2_000);
		expect(asked).toBe(1);
		await time.pass(RETRY_MS);
		expect(asked).toBe(2);
		await time.pass(RETRY_MS);
		expect(asked).toBe(3);
		// Obtained, so next at half its term.
		await time.pass(RETRY_MS);
		expect(asked).toBe(3);
	});

	it('a failed request is a try like any other', async () => {
		const time = clock();
		let asked = 0;
		renewing(ticket(2), {
			ticket: () => ((asked += 1), Promise.reject(new Error('gone'))),
			send: () => true,
			after: time.after
		});
		await time.pass(1_000 + RETRY_MS);
		expect(asked).toBe(2);
	});
});
