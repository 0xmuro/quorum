// SPDX-License-Identifier: AGPL-3.0-only

// Message driver of the core room (crates/quorum-wasm-room): page events in, room requests out,
// plus its timer. It decides nothing; the worker and tests both use it.

import type { Clock } from '#lib/call/host.ts';
import {
	RoomFailure,
	RoomOutputKind,
	ServiceAnswer as Answer,
	type RoomMember,
	type RoomOutput
} from '#lib/core/room-pkg/quorum_room.js';
import type { RoomEvent, RoomInput, RoomProblem, Seat, ServiceAnswer } from './messages.ts';

export class RoomDriver {
	readonly #member: RoomMember;
	readonly #clock: Clock;
	readonly #post: (event: RoomEvent) => void;
	#cancel: (() => void) | null = null;

	constructor(member: RoomMember, clock: Clock, post: (event: RoomEvent) => void) {
		this.#member = member;
		this.#clock = clock;
		this.#post = post;
	}

	handle(input: RoomInput): void {
		const member = this.#member;
		const now = this.#clock.now();
		switch (input.type) {
			case 'group':
				member.setGroup(input.on);
				break;
			case 'ticket':
				this.#ticket(input.request, input.fingerprint);
				break;
			case 'joined':
				member.joined(now, input.member, Uint32Array.from(input.others));
				break;
			case 'peerJoined':
				member.peerJoined(input.member);
				break;
			case 'peerLeft':
				member.peerLeft(now, input.member);
				break;
			case 'received':
				member.received(now, input.from, input.data);
				break;
			case 'claimAnswered':
				member.claimAnswered(now, answer(input.answer));
				break;
			case 'commitAnswered':
				member.commitAnswered(now, answer(input.answer));
				break;
			case 'commitHeard':
				member.commitHeard(now, input.epoch, input.commit);
				break;
			case 'welcomeLeft':
				member.welcomeLeft(now, input.accepted);
				break;
			case 'welcomeFetched':
				member.welcomeFetched(now, input.welcome);
				break;
			case 'description':
				member.description(now, input.to, input.negotiation, input.offer, input.sdp);
				break;
			case 'candidate':
				member.candidate(
					now,
					input.to,
					input.negotiation,
					input.candidate,
					input.mid,
					input.line
				);
				break;
			case 'exclude':
				member.exclude(now, input.member);
				break;
			case 'word':
				member.giveWord(now, input.on, input.keys, input.keyLength);
				break;
			case 'hand':
				member.raiseHand(now, input.up);
				break;
			case 'joinedWaiting':
				member.joinedWaiting(now, input.member);
				break;
			case 'opened':
				member.opened(now, Uint32Array.from(input.others));
				break;
			case 'knocked':
				member.knocked(now, input.member);
				break;
			case 'approve':
				member.approve(now, input.member);
				break;
			case 'decline':
				member.decline(now, input.member);
				break;
		}
		this.#drain();
	}

	/** Signs a relay ticket request, if in a group. */
	#ticket(request: number, fingerprint: Uint8Array): void {
		try {
			const signed = this.#member.relayTicket(fingerprint);
			const { epoch, signature } = signed;
			signed.free();
			this.#post({ type: 'ticket', request, epoch, signature });
		} catch {
			this.#post({ type: 'ticketRefused', request });
		}
	}

	close(): void {
		this.#cancel?.();
		this.#cancel = null;
	}

	#drain(): void {
		for (let out = this.#member.nextOutput(); out; out = this.#member.nextOutput()) {
			const event = eventOf(out);
			out.free();
			this.#post(event);
		}
		this.#arm();
	}

	#arm(): void {
		this.close();
		const due = this.#member.deadline();
		if (due === undefined) return;
		// Timers may fire early, hence one extra millisecond.
		const delay = Math.max(0, Math.ceil(due - this.#clock.now())) + 1;
		this.#cancel = this.#clock.after(delay, () => {
			this.#cancel = null;
			this.#member.tick(this.#clock.now());
			this.#drain();
		});
	}
}

function answer(service: ServiceAnswer): Answer {
	switch (service) {
		case 'accepted':
			return Answer.Accepted;
		case 'behind':
			return Answer.Behind;
		case 'unclaimed':
			return Answer.Unclaimed;
		case 'refused':
			return Answer.Refused;
	}
}

const problems: Record<RoomFailure, RoomProblem> = {
	[RoomFailure.None]: 'broken',
	[RoomFailure.NoAnswer]: 'noAnswer',
	[RoomFailure.Refused]: 'refused',
	[RoomFailure.Excluded]: 'excluded',
	[RoomFailure.Replaced]: 'replaced',
	[RoomFailure.Declined]: 'declined',
	[RoomFailure.Taken]: 'taken',
	[RoomFailure.OutOfStep]: 'outOfStep',
	[RoomFailure.Broken]: 'broken'
};

function eventOf(out: RoomOutput): RoomEvent {
	switch (out.kind) {
		case RoomOutputKind.Send:
			return { type: 'send', to: out.member, data: out.bytes };
		case RoomOutputKind.Claim:
			return { type: 'claim', epoch: out.epoch, key: out.key, signature: out.signature };
		case RoomOutputKind.Commit:
			return {
				type: 'commit',
				fromEpoch: out.epoch,
				commit: out.bytes,
				nextKey: out.key,
				signature: out.signature
			};
		case RoomOutputKind.LeaveWelcome:
			return {
				type: 'leaveWelcome',
				id: out.id,
				welcome: out.bytes,
				signature: out.signature
			};
		case RoomOutputKind.FetchWelcome:
			return { type: 'fetchWelcome', id: out.id };
		case RoomOutputKind.Secured:
			return { type: 'secured', member: out.member, offer: out.offer };
		case RoomOutputKind.Unsecured:
			return { type: 'unsecured', member: out.member };
		case RoomOutputKind.HeardDescription:
			return {
				type: 'heardDescription',
				from: out.member,
				negotiation: out.negotiation,
				offer: out.offer,
				sdp: out.text
			};
		case RoomOutputKind.HeardCandidate:
			return {
				type: 'heardCandidate',
				from: out.member,
				negotiation: out.negotiation,
				candidate: out.text,
				mid: out.mid ?? null,
				line: out.line ?? null
			};
		case RoomOutputKind.Epoch:
			return { type: 'epoch', epoch: out.epoch };
		case RoomOutputKind.Knock:
			return { type: 'knock', member: out.member, name: out.text };
		case RoomOutputKind.KnockGone:
			return { type: 'knockGone', member: out.member };
		case RoomOutputKind.Waiting:
			return { type: 'waiting' };
		case RoomOutputKind.Gate:
			return { type: 'gate', epoch: out.epoch, signature: out.signature };
		case RoomOutputKind.PutOut:
			return {
				type: 'putOut',
				epoch: out.epoch,
				member: out.member,
				signature: out.signature
			};
		case RoomOutputKind.Failed:
			return { type: 'failed', problem: problems[out.failure] };
		case RoomOutputKind.Roster:
			return {
				type: 'roster',
				seats: seatsOf(out.seats, out.names, out.key, out.negotiation)
			};
		case RoomOutputKind.Talk:
			return { type: 'talk', on: out.offer, leaves: Array.from(out.seats) };
		case RoomOutputKind.Hands:
			return { type: 'hands', leaves: Array.from(out.seats) };
	}
}

/**
 * Roster seats: four numbers each (leaf, own, server number or 0, has keys), a name, and a
 * `keyLength`-byte signature key in `keys`.
 */
function seatsOf(
	numbers: Uint32Array | number[],
	names: string[],
	keys: Uint8Array,
	keyLength: number
): Seat[] {
	const seats: Seat[] = [];
	for (let at = 0; at + 3 < numbers.length; at += 4) {
		const member = numbers[at + 2];
		seats.push({
			leaf: numbers[at],
			own: numbers[at + 1] === 1,
			member: member === 0 ? null : member,
			name: names[at / 4] ?? '',
			secured: numbers[at + 3] === 1,
			key: keys.slice((at / 4) * keyLength, (at / 4 + 1) * keyLength)
		});
	}
	return seats;
}
