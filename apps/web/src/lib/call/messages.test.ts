// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import vectors from '../../../../../spec/test-vectors/signals.json';
import {
	MAX_SIGNAL_BYTES,
	fromBase64,
	readCommit,
	readIce,
	readJoinReply,
	readMember,
	readOpened,
	readReason,
	readRefusal,
	readSignal,
	readMembers,
	readTicket,
	toBase64
} from './messages.ts';

describe('what arrives from the room channel', () => {
	it('reads a join reply', () => {
		expect(readJoinReply({ member: 2, others: [1] })).toEqual({
			member: 2,
			others: [1],
			gated: false,
			relay: false
		});
		expect(readJoinReply({ member: 1, others: [], relay: true })).toEqual({
			member: 1,
			others: [],
			gated: false,
			relay: true
		});
		// Only boolean true counts.
		expect(readJoinReply({ member: 1, others: [], relay: 'yes' })?.relay).toBe(false);
		const bad: unknown[] = [
			null,
			{},
			{ others: [] },
			{ member: 0, others: [] },
			{ member: 1, others: 'x' },
			{ member: 1, others: [0] },
			{ member: 1, others: [1.5] },
			{ member: 1, others: [2 ** 32] }
		];
		for (const reply of bad) expect(readJoinReply(reply), JSON.stringify(reply)).toBeNull();
		expect(readJoinReply({ member: 3, others: [], gated: true })).toEqual({
			member: 3,
			others: [],
			gated: true,
			relay: false
		});
		expect(readOpened({ position: 0, others: [1, 2] })).toEqual([1, 2]);
		for (const other of [{ position: 1 }, { position: 0 }, { position: 0, others: ['1'] }]) {
			expect(readOpened(other)).toBeNull();
		}
	});

	it('reads a member and a refusal', () => {
		expect(readMember({ member: 7 })).toBe(7);
		expect(readMember({ member: -1 })).toBeNull();
		expect(readReason({ reason: 'room_full' })).toBe('room_full');
		expect(readReason({ reason: 5 })).toBe('');
		expect(readReason(undefined)).toBe('');
		expect(readRefusal({ reason: 'claimed', epoch: 3 })).toBe('behind');
		expect(readRefusal({ reason: 'stale_epoch', epoch: 3 })).toBe('behind');
		expect(readRefusal({ reason: 'unclaimed' })).toBe('unclaimed');
		expect(readRefusal({ reason: 'bad_signature' })).toBe('refused');
		expect(readRefusal(null)).toBe('refused');
	});

	it('reads what the server passes on, as the shared vectors say', () => {
		// A truncated file must fail.
		expect(vectors.accepted.length).toBeGreaterThanOrEqual(3);
		for (const { name, sent, relayed } of vectors.accepted) {
			const read = readSignal({ ...relayed, from: 7 });
			expect(read?.from, name).toBe(7);
			expect(read && toBase64(read.data), name).toBe(sent.data);
		}
	});

	it('reads nothing else', () => {
		expect(vectors.unreadable_by_client.length).toBeGreaterThanOrEqual(8);
		for (const payload of [...vectors.unreadable_by_client, 'offer', null]) {
			expect(readSignal(payload), JSON.stringify(payload)).toBeNull();
		}
	});

	it('takes no more than a signal may hold', () => {
		const most = new Uint8Array(MAX_SIGNAL_BYTES).fill(7);
		expect(readSignal({ from: 1, data: toBase64(most) })?.data).toEqual(most);
		const over = new Uint8Array(MAX_SIGNAL_BYTES + 1);
		expect(readSignal({ from: 1, data: toBase64(over) })).toBeNull();
		expect(fromBase64('AAAA', 2)).toBeNull();
	});

	it('reads a commit of the delivery service', () => {
		expect(readCommit({ epoch: 4, payload: 'AQI=' })).toEqual({
			epoch: 4,
			commit: Uint8Array.of(1, 2)
		});
		for (const bad of [{ payload: 'AQI=' }, { epoch: -1, payload: 'AQI=' }, { epoch: 4 }]) {
			expect(readCommit(bad), JSON.stringify(bad)).toBeNull();
		}
	});
});

describe('what a connection may be made with', () => {
	const relay = {
		urls: ['turn:t.example:3478', 'turns:t.example'],
		username: 'u',
		credential: 'p'
	};

	it('is read from the server as a browser takes it', () => {
		const reply = { servers: [{ urls: ['stun:t.example:3478'] }, relay] };
		expect(readIce(reply)).toEqual([{ urls: ['stun:t.example:3478'] }, relay]);
	});

	it('loses what does not fit and keeps the rest', () => {
		const long = 'x'.repeat(257);
		const reply = {
			servers: [
				{ urls: ['http://evil.example', 'stun:good.example', 7, `stun:${long}`] },
				{ urls: ['turn:nopassword.example', 'stun:kept.example'] },
				{ urls: ['turn:long.example'], username: long, credential: 'p' },
				'nonsense'
			]
		};
		expect(readIce(reply)).toEqual([
			{ urls: ['stun:good.example'] },
			{ urls: ['stun:kept.example'] }
		]);
		for (const none of [null, {}, { servers: 'x' }, { servers: [{}] }]) {
			expect(readIce(none)).toEqual([]);
		}
	});

	it('is bounded in number', () => {
		const many = { urls: Array.from({ length: 20 }, (_, i) => `stun:${i}.example`) };
		const read = readIce({ servers: Array.from({ length: 20 }, () => many) });
		expect(read).toHaveLength(4);
		expect(read[0]?.urls).toHaveLength(8);
	});
});

describe('a ticket of the relay', () => {
	it('is read only in the shape the control plane makes it, with the relay it is for', () => {
		const ticket = 'A'.repeat(100) + '-_'.repeat(57);
		const relay = '0123456789abcdef'.repeat(2);
		expect(ticket).toHaveLength(214);
		expect(readTicket({ ticket, relay })).toEqual({ ticket, relay });
		for (const bad of [
			null,
			{},
			{ ticket },
			{ ticket: 5, relay },
			{ ticket: ticket.slice(1), relay },
			{ ticket: ticket + 'A', relay },
			{ ticket: ticket.replace('A', '+'), relay },
			{ ticket: ticket.replace('A', '='), relay },
			{ ticket: ticket.replace('A', ' '), relay },
			{ ticket, relay: relay.slice(1) },
			{ ticket, relay: relay.toUpperCase() },
			{ ticket, relay: '../'.repeat(10) + 'ab' },
			{ ticket, relay: 7 }
		]) {
			expect(readTicket(bad)).toBeNull();
		}
	});
});

describe('who came or went', () => {
	it('is a list of members, and nothing else is taken for one', () => {
		expect(readMembers({ members: [3, 1, 2] })).toEqual([3, 1, 2]);
		expect(readMembers({ members: [] })).toEqual([]);
		for (const bad of [
			null,
			{},
			{ member: 3 },
			{ members: 3 },
			{ members: [0] },
			{ members: [-1] },
			{ members: [1.5] },
			{ members: ['1'] },
			{ members: Array.from({ length: 100_001 }, (_, i) => i + 1) }
		]) {
			expect(readMembers(bad)).toBeNull();
		}
	});
});
