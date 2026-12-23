// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { Guarding } from './guarding.ts';

/** Current state of `ready`. */
async function state(guarding: Guarding): Promise<string> {
	let outcome = 'waiting';
	guarding.ready().then(
		() => (outcome = 'guarded'),
		() => (outcome = 'refused')
	);
	await new Promise((resolve) => setTimeout(resolve, 0));
	return outcome;
}

describe('a connection waits for its worker', () => {
	it('until every end has been spoken for', async () => {
		const guarding = new Guarding(4);
		for (let heard = 0; heard < 3; heard += 1) guarding.heard();
		expect(await state(guarding)).toBe('waiting');
		guarding.heard();
		expect(await state(guarding)).toBe('guarded');
	});

	it('and goes nowhere once abandoned, whatever is heard later', async () => {
		const guarding = new Guarding(2);
		guarding.heard();
		guarding.abandon();
		guarding.heard();
		expect(await state(guarding)).toBe('refused');
	});

	it('stays guarded when closed afterwards', async () => {
		const guarding = new Guarding(1);
		guarding.heard();
		guarding.abandon();
		expect(await state(guarding)).toBe('guarded');
	});

	it('is never guarded with no end at all', async () => {
		expect(await state(new Guarding(0))).toBe('refused');
	});
});
