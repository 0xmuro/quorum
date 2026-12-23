// SPDX-License-Identifier: AGPL-3.0-only
import { describe, expect, it } from 'vitest';
import { KeyWait } from './keywait.ts';

/** A clock the test advances. */
function manual() {
	const timers: { at: number; run: () => void }[] = [];
	let now = 0;
	return {
		after: (ms: number, run: () => void) => void timers.push({ at: now + ms, run }),
		async pass(ms: number) {
			now += ms;
			for (const timer of timers.filter((t) => t.at <= now)) {
				timers.splice(timers.indexOf(timer), 1);
				timer.run();
			}
			await Promise.resolve();
			await Promise.resolve();
		}
	};
}

/** A frame that opens once its keys are present. */
function frame(keysNeeded: { here: boolean }) {
	return { attempt: () => keysNeeded.here, lacked: () => !keysNeeded.here };
}

describe('a frame whose key is not here yet', () => {
	it('waits for the next keys and opens then', async () => {
		const clock = manual();
		const wait = new KeyWait(1_000, clock.after);
		const keys = { here: false };
		const { attempt, lacked } = frame(keys);
		const result = wait.open(wait.end(), attempt, lacked);
		await clock.pass(300);
		keys.here = true;
		wait.changed();
		expect(await result).toBe('waited');
	});

	it('is dropped if the keys do not change in time, and the next of that end does not wait', async () => {
		const clock = manual();
		const wait = new KeyWait(1_000, clock.after);
		const end = wait.end();
		const keys = { here: false };
		const { attempt, lacked } = frame(keys);
		const first = wait.open(end, attempt, lacked);
		await clock.pass(1_000);
		expect(await first).toBe('dropped');
		// Without a key change the next is dropped at once.
		expect(await wait.open(end, attempt, lacked)).toBe('dropped');
		// After a key change it may wait again.
		wait.changed();
		const third = wait.open(end, attempt, lacked);
		keys.here = true;
		wait.changed();
		expect(await third).toBe('waited');
	});

	it('another end still waits after one end waited in vain', async () => {
		const clock = manual();
		const wait = new KeyWait(1_000, clock.after);
		const keys = { here: false };
		const { attempt, lacked } = frame(keys);
		const one = wait.open(wait.end(), attempt, lacked);
		await clock.pass(1_000);
		expect(await one).toBe('dropped');
		const other = wait.open(wait.end(), attempt, lacked);
		keys.here = true;
		wait.changed();
		expect(await other).toBe('waited');
	});

	it('a frame that failed for another reason than its key does not wait', async () => {
		const wait = new KeyWait(1_000, manual().after);
		expect(
			await wait.open(
				wait.end(),
				() => false,
				() => false
			)
		).toBe('dropped');
	});

	it('a frame that opens at once does not wait', async () => {
		const wait = new KeyWait(1_000, manual().after);
		expect(
			await wait.open(
				wait.end(),
				() => true,
				() => false
			)
		).toBe('opened');
	});

	it('waits no longer than its time', async () => {
		const clock = manual();
		const wait = new KeyWait(1_000, clock.after);
		let settled = false;
		const result = wait
			.open(
				wait.end(),
				() => false,
				() => true
			)
			.then((r) => ((settled = true), r));
		await clock.pass(999);
		expect(settled).toBe(false);
		await clock.pass(1);
		expect(await result).toBe('dropped');
	});
});
