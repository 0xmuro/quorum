// SPDX-License-Identifier: AGPL-3.0-only

// Messages between the page and the room worker. The worker holds the MLS group and media keys,
// which are never sent. What crosses is server traffic, the two browsers' descriptions and
// candidates, and at start the signing key seed, which the page keeps per tab.

export type Kind = 'audio' | 'video';

/** Delivery service answer. */
export type ServiceAnswer = 'accepted' | 'behind' | 'unclaimed' | 'refused';

/** Why a stay ended. */
export type RoomProblem =
	| 'noAnswer'
	| 'refused'
	| 'excluded'
	| 'replaced'
	| 'declined'
	| 'taken'
	| 'outOfStep'
	| 'broken'
	/** Set by the page: the organizer joined elsewhere. */
	| 'elsewhere'
	/** Set by the page: the server came back with another call transport. */
	| 'changed';

/** A group seat, by the leaf its frames name. */
export interface Seat {
	leaf: number;
	own: boolean;
	/** Server member number, if known. */
	member: number | null;
	name: string;
	secured: boolean;
	/** Signature key, used to give the floor. */
	key: Uint8Array;
}

/** Messages from the page to the room. */
export type RoomInput =
	/** The call is relayed and holds eight. Sent before `joined`. */
	| { type: 'group'; on: boolean }
	/** Certificate of a relay connection, for the ticket request. */
	| { type: 'ticket'; request: number; fingerprint: Uint8Array }
	| { type: 'joined'; member: number; others: number[] }
	| { type: 'peerJoined'; member: number }
	| { type: 'peerLeft'; member: number }
	| { type: 'received'; from: number; data: Uint8Array }
	| { type: 'claimAnswered'; answer: ServiceAnswer }
	| { type: 'commitAnswered'; answer: ServiceAnswer }
	| { type: 'commitHeard'; epoch: number; commit: Uint8Array }
	| { type: 'welcomeLeft'; accepted: boolean }
	| { type: 'welcomeFetched'; welcome: Uint8Array | null }
	| { type: 'description'; to: number; negotiation: number; offer: boolean; sdp: string }
	| {
			type: 'candidate';
			to: number;
			negotiation: number;
			candidate: string;
			mid: string | null;
			line: number | null;
	  }
	| { type: 'exclude'; member: number }
	/**
	 * The organizer's floor list: `keys` holds keys of `keyLength` bytes each; `on` false lets
	 * everybody speak.
	 */
	| { type: 'word'; on: boolean; keys: Uint8Array; keyLength: number }
	/** Raise or lower the hand. */
	| { type: 'hand'; up: boolean }
	| { type: 'joinedWaiting'; member: number }
	| { type: 'opened'; others: number[] }
	| { type: 'knocked'; member: number }
	| { type: 'approve'; member: number }
	| { type: 'decline'; member: number };

/** Requests and events from the room. */
export type RoomEvent =
	| { type: 'send'; to: number; data: Uint8Array }
	| { type: 'claim'; epoch: number; key: Uint8Array; signature: Uint8Array }
	| {
			type: 'commit';
			fromEpoch: number;
			commit: Uint8Array;
			nextKey: Uint8Array;
			signature: Uint8Array;
	  }
	| { type: 'leaveWelcome'; id: Uint8Array; welcome: Uint8Array; signature: Uint8Array }
	| { type: 'fetchWelcome'; id: Uint8Array }
	| { type: 'secured'; member: number; offer: boolean }
	| { type: 'unsecured'; member: number }
	| { type: 'heardDescription'; from: number; negotiation: number; offer: boolean; sdp: string }
	| {
			type: 'heardCandidate';
			from: number;
			negotiation: number;
			candidate: string;
			mid: string | null;
			line: number | null;
	  }
	| { type: 'epoch'; epoch: number }
	| { type: 'knock'; member: number; name: string }
	| { type: 'knockGone'; member: number }
	| { type: 'waiting' }
	| { type: 'gate'; epoch: number; signature: Uint8Array }
	/** Ask the server to remove `member`. */
	| { type: 'putOut'; epoch: number; member: number; signature: Uint8Array }
	| { type: 'roster'; seats: Seat[] }
	/** Speakers by leaf, organizer included; `on` is talk mode. */
	| { type: 'talk'; on: boolean; leaves: number[] }
	/** Raised hands by leaf. */
	| { type: 'hands'; leaves: number[] }
	/** Signature proving membership to the control plane. */
	| { type: 'ticket'; request: number; epoch: number; signature: Uint8Array }
	| { type: 'ticketRefused'; request: number }
	| { type: 'failed'; problem: RoomProblem };

/** Options of one connection's frame transform. */
export interface TransformOptions {
	/** Connection of the stay that owns the end. */
	connection: number;
	side: 'send' | 'receive';
	kind: Kind;
	/** Slot of a relay receiving end, shared by its audio and video. */
	slot?: number;
	/** The end belongs to the screen line. */
	screen?: true;
}

export interface FrameCounts {
	sealed: number;
	opened: number;
	/** Frames neither sent nor played: no key or failed to open. */
	dropped: number;
	/** Frames that arrived before their key and opened later. */
	waited: number;
}

export type ToWorker =
	| { type: 'start'; fragment: string; seed: Uint8Array; name: string; rekeyAfterMs?: number }
	| { type: 'input'; input: RoomInput };

export type FromWorker =
	| { type: 'room'; event: RoomEvent }
	/** One more end is connected to the worker and ready. */
	| { type: 'guarding'; connection: number }
	/** The worker cannot run. */
	| { type: 'broken' }
	/** First frame of the other member's stream of this kind opened. */
	| { type: 'playable'; connection: number; kind: Kind; screen?: true }
	/** A slot's frame opened naming this sender; repeated on change. */
	| {
			type: 'sender';
			connection: number;
			kind: Kind;
			slot: number;
			sender: number;
			screen?: true;
	  }
	| ({ type: 'frames' } & FrameCounts);
