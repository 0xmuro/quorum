// SPDX-License-Identifier: AGPL-3.0-only

import { beforeAll, describe, expect, it } from 'vitest';
import vectors from '../../../../../spec/test-vectors/invitation.json';
import { loadCoreForTests } from '#lib/core/testing.ts';
import { remember } from './address.ts';
import { invitationTo, type Reading } from './invitations.ts';

beforeAll(() => {
	loadCoreForTests();
});

const [first, second] = vectors.accepted;

function given(room: string, fragment: string): Reading {
	remember(room, fragment);
	return invitationTo(room);
}

function problem(reading: Reading): string {
	return 'problem' in reading ? reading.problem : 'none';
}

describe('the invitation of a room', () => {
	it('is read from what the address carried, as the shared vectors say', () => {
		const reading = given(first.room, `#${first.fragment}`);
		expect('invitation' in reading && reading.invitation.accessPass()).toBe(first.access);
	});

	it('stays for the tab once given', () => {
		expect(problem(invitationTo(second.room))).toBe('missing');
		given(second.room, second.fragment);
		const again = invitationTo(second.room);
		expect('invitation' in again && again.invitation.fragment()).toBe(second.fragment);
	});

	it('is refused when it is for another room, damaged or newer', () => {
		const stranger = '0'.repeat(32);
		expect(problem(given(stranger, first.fragment))).toBe('elsewhere');
		expect(problem(given(first.room, first.fragment.slice(1)))).not.toBe('none');
		const newer = vectors.refused.find((c) => c.why === 'unknown_version')!;
		expect(problem(given(first.room, newer.fragment))).toBe('newer');
	});
});
