// SPDX-License-Identifier: AGPL-3.0-only

// Host of a call: passes events to the call engine and the room and carries out their answers. The
// engine (crates/quorum-core) and the room (crates/quorum-room, in its worker) make every decision;
// this file only connects them to the control connection, the browser's connections and the clock.

import type { PresentAnswer, RelayTicket } from './messages.ts';
import {
	CallPhase,
	Engine,
	Failure,
	OutputKind,
	PeerStatus,
	type CoreOutput
} from '#lib/core/pkg/quorum.js';
import type { RoomEvent, RoomInput, RoomProblem, Seat, ServiceAnswer } from '#lib/room/messages.ts';

/** An address a browser offers. */
export interface Address {
	candidate: string;
	mid: string | null;
	line: number | null;
}

export interface ControlEvents {
	/**
	 * Joined as `member` with `others` present. `gated`: waiting, with no one named. `relay`: the
	 * call is relayed and holds up to eight.
	 */
	joined(member: number, others: number[], gated: boolean, relay: boolean): void;
	/** Somebody waits to be admitted. */
	knock(member: number): void;
	/** The organizer of a closed room left; this member waits again. */
	held(): void;
	/** The organizer joined again elsewhere and took this place. */
	replaced(): void;
	/** The group removed this member and the server put it out of the room. */
	excluded(): void;
	/** The members present, told to one who was waiting. */
	opened(others: number[]): void;
	refused(reason: string): void;
	failed(): void;
	peerJoined(member: number): void;
	peerLeft(member: number): void;
	/** Bytes from another member. */
	passed(from: number, data: Uint8Array): void;
	/** Another member's commit and the epoch it led to. */
	commit(epoch: number, commit: Uint8Array): void;
	/** The presenting member, or `null`. */
	presenter(member: number | null): void;
}

export interface ControlSession {
	pass(to: number, data: Uint8Array): void;
	claim(epoch: number, key: Uint8Array, signature: Uint8Array): Promise<ServiceAnswer>;
	commit(
		fromEpoch: number,
		commit: Uint8Array,
		nextKey: Uint8Array,
		signature: Uint8Array
	): Promise<ServiceAnswer>;
	leaveWelcome(id: Uint8Array, welcome: Uint8Array, signature: Uint8Array): Promise<boolean>;
	fetchWelcome(id: Uint8Array): Promise<Uint8Array | null>;
	/** Ask the server to hold newcomers. */
	gate(epoch: number, signature: Uint8Array): void;
	/** Ask the server to remove `member`, already removed from the group. */
	putOut(epoch: number, member: number, signature: Uint8Array): void;
	/** Starts or stops presenting: one member at a time, in a closed room only the organizer. */
	present(on: boolean): Promise<PresentAnswer>;
	/** ICE servers for a new connection; empty if the server gives none. */
	ice(): Promise<RTCIceServer[]>;
	/**
	 * A relay ticket for a connection with this certificate, granted on this member's delivery
	 * signature; `null` if refused.
	 */
	relayTicket(
		epoch: number,
		fingerprint: Uint8Array,
		signature: Uint8Array
	): Promise<RelayTicket | null>;
	close(): void;
}

export interface Control {
	open(room: string, events: ControlEvents): ControlSession;
}

export interface PeerHooks {
	description(offer: boolean, sdp: string): void;
	address(address: Address): void;
	connected(): void;
	/** The path to the other browser is lost and may recover. */
	interrupted(): void;
	failed(): void;
}

/** One browser connection. The host calls it one operation at a time, in engine order. */
export interface Peer {
	offer(): Promise<void>;
	apply(offer: boolean, sdp: string): Promise<void>;
	add(address: Address): Promise<void>;
	/** Replaces the sent video track; the sender and its transform stay. */
	picture(track: MediaStreamTrack): Promise<void>;
	/** Replaces the sent audio track the same way. */
	sound(track: MediaStreamTrack): Promise<void>;
	/** Shows a screen or document on the screen line, or nothing. */
	screen(track: MediaStreamTrack | null): Promise<void>;
	/** Key frames of the video encoded so far; 0 if the browser does not report it. */
	keyFrames(): Promise<number>;
	close(): void;
}

/** Callbacks of the relay connection. */
export interface RelayHooks {
	/** A ticket for a connection whose certificate has this SHA-256 (of its DER). */
	ticket(fingerprint: Uint8Array): Promise<RelayTicket | null>;
	connected(): void;
	/** The path to the relay is lost and may recover. */
	interrupted(): void;
	failed(): void;
}

/** The single connection to the relay, carrying everyone. */
export interface RelayPeer {
	picture(track: MediaStreamTrack): Promise<void>;
	sound(track: MediaStreamTrack): Promise<void>;
	/** Shows a screen or document on the screen line, or nothing. */
	screen(track: MediaStreamTrack | null): Promise<void>;
	/** Key frames of the video encoded so far; 0 if the browser does not report it. */
	keyFrames(): Promise<number>;
	close(): void;
}

export interface Peers {
	open(offerer: boolean, hooks: PeerHooks, servers: Promise<RTCIceServer[]>): Peer;
	/** Connection to the relay, where calls are relayed. */
	relay?(hooks: RelayHooks): RelayPeer;
}

/** The room of one stay, in its worker. */
export interface RoomPort {
	tell(input: RoomInput): void;
	/** Ends the stay and discards its keys. */
	close(): void;
}

export interface Rooms {
	open(events: (event: RoomEvent) => void): RoomPort;
}

export interface Clock {
	/** Monotonic milliseconds. */
	now(): number;
	/** Runs `run` after `ms`; returns a cancel function. */
	after(ms: number, run: () => void): () => void;
}

export interface CallView {
	phase: CallPhase;
	peer: PeerStatus;
	failure: Failure;
	controlLost: boolean;
	/** Other members in the room, per the server. */
	others: number;
	/** The member holding the keys of the current epoch, if any. */
	secured: number | null;
	/** Epoch of the room's group; `null` without a group. */
	epoch: number | null;
	/** Why the stay ended unasked. */
	problem: RoomProblem | null;
	/** Somebody waiting for the user's decision. */
	knock: { member: number; name: string } | null;
	/** A person is deciding on admission. */
	waiting: boolean;
	/** Nobody has opened the room yet; asking again. */
	unopened: boolean;
	/** The call is relayed. */
	relay: boolean;
	/** Group members of a relayed call, by frame leaf. */
	roster: Seat[];
	/** Speakers by leaf, organizer included; `null` while everybody speaks. */
	talk: number[] | null;
	/** Leaves of members with a raised hand, in talk mode. */
	hands: number[];
	/** Server number of the presenter, or `null`. */
	presenter: number | null;
	/** This member presents. */
	presenting: boolean;
}

export const idleView: CallView = {
	phase: CallPhase.Idle,
	peer: PeerStatus.Alone,
	failure: Failure.None,
	controlLost: false,
	others: 0,
	secured: null,
	epoch: null,
	problem: null,
	knock: null,
	waiting: false,
	unopened: false,
	relay: false,
	roster: [],
	talk: null,
	hands: [],
	presenter: null,
	presenting: false
};

export interface HostParts {
	control: Control;
	rooms: Rooms;
	peers: Peers;
	clock: Clock;
	changed(view: CallView): void;
}

interface Connection {
	peer: Peer;
	queue: Promise<void>;
}

export class CallHost {
	readonly #engine = new Engine();
	readonly #parts: HostParts;
	readonly #connections = new Map<number, Connection>();
	readonly #timers = new Set<() => void>();
	/** Relay ticket requests the room has not signed yet. */
	readonly #tickets = new Map<
		number,
		{
			connection: number;
			fingerprint: Uint8Array;
			resolve: (ticket: RelayTicket | null) => void;
		}
	>();
	#requests = 0;
	/**
	 * Whether this stay is relayed, per the first join; `null` before it. It never changes: a
	 * group cannot become a call of two, nor the reverse.
	 */
	#carried: boolean | null = null;
	/** Other members holding the group keys (relayed call). */
	readonly #holders = new Set<number>();
	#session: ControlSession | null = null;
	#room: RoomPort | null = null;
	readonly #others = new Set<number>();
	/** This member's number at the server. */
	#me = 0;
	/** Control session counter; events of a closed session are ignored. */
	#sessions = 0;
	#pumping = false;
	#disposed = false;
	#view: CallView = { ...idleView };
	/** The presented track, if any. */
	#screen: MediaStreamTrack | null = null;

	constructor(parts: HostParts) {
		this.#parts = parts;
	}

	get view(): CallView {
		return this.#view;
	}

	/** Throws if `room` is not a room id. */
	join(room: string): void {
		this.#view = {
			...this.#view,
			failure: Failure.None,
			controlLost: false,
			problem: null,
			knock: null,
			waiting: false,
			unopened: false
		};
		this.#tell((engine, now) => engine.join(now, room));
	}

	leave(): void {
		this.#stopPresenting();
		this.#tell((engine, now) => engine.leave(now));
	}

	/** Removes the other member; from then on newcomers need the user's approval. */
	exclude(): void {
		const member = this.#view.secured;
		if (member === null) return;
		// A removed member no longer counts for key agreement.
		this.#others.delete(member);
		this.#view = { ...this.#view, others: this.#others.size };
		this.#room?.tell({ type: 'exclude', member });
	}

	/** Removes a group member by its server number. */
	excludeMember(member: number): void {
		this.#others.delete(member);
		this.#view = { ...this.#view, others: this.#others.size };
		this.#room?.tell({ type: 'exclude', member });
	}

	/**
	 * Lets the members with these signature keys speak (talk mode), or everybody (`null`).
	 * Organizer only.
	 */
	giveWord(keys: Uint8Array[] | null): void {
		const length = keys?.[0]?.length ?? 0;
		const flat = new Uint8Array((keys?.length ?? 0) * length);
		keys?.forEach((key, at) => flat.set(key, at * length));
		this.#room?.tell({ type: 'word', on: keys !== null, keys: flat, keyLength: length });
	}

	/** Raises or lowers this member's hand in talk mode. */
	raiseHand(up: boolean): void {
		this.#room?.tell({ type: 'hand', up });
	}

	/** Admits or refuses the member who knocks. */
	answerKnock(letIn: boolean): void {
		const knock = this.#view.knock;
		if (!knock) return;
		this.#room?.tell({ type: letIn ? 'approve' : 'decline', member: knock.member });
		this.#view = { ...this.#view, knock: null };
		this.#parts.changed(this.#view);
	}

	/**
	 * Presents a screen or document on every connection once the server allows it: one member at
	 * a time, in a closed room only the organizer. Returns the reason if refused; the caller then
	 * stops the track. `null` stops presenting.
	 */
	async present(track: MediaStreamTrack | null): Promise<PresentAnswer> {
		const session = this.#session;
		if (!track) {
			this.#stopPresenting();
			if (session) await session.present(false);
			return 'ok';
		}
		if (!session) return 'not_inside';
		const answer = await session.present(true);
		if (answer !== 'ok' || this.#disposed) return answer;
		this.#screen = track;
		this.#view = { ...this.#view, presenting: true };
		this.#parts.changed(this.#view);
		await this.#replace((peer) => peer.screen(track));
		return 'ok';
	}

	#stopPresenting(): void {
		if (!this.#screen) return;
		this.#screen = null;
		this.#view = { ...this.#view, presenting: false };
		this.#parts.changed(this.#view);
		void this.#replace((peer) => peer.screen(null));
	}

	/** Replaces the video on every connection, in order with its other operations. */
	async picture(track: MediaStreamTrack): Promise<void> {
		await this.#replace((peer) => peer.picture(track));
	}

	/** Highest key frame count of any connection; 0 if none or unknown. */
	async keyFrames(): Promise<number> {
		const counts = await Promise.all(
			[...this.#connections.values()].map((c) => c.peer.keyFrames())
		);
		return Math.max(0, ...counts);
	}

	/** Replaces the audio on every connection, for a newly chosen microphone. */
	async sound(track: MediaStreamTrack): Promise<void> {
		await this.#replace((peer) => peer.sound(track));
	}

	async #replace(change: (peer: Peer) => Promise<void>): Promise<void> {
		const done = [...this.#connections].map(([connection, entry]) => {
			this.#queue(connection, change);
			return entry.queue;
		});
		await Promise.all(done);
	}

	/** Leaves if needed and frees the engine. The host is unusable afterwards. */
	dispose(): void {
		if (!this.#engine.isIdle()) this.leave();
		for (const cancel of this.#timers) cancel();
		this.#timers.clear();
		this.#engine.free();
		this.#disposed = true;
	}

	#tell(input: (engine: Engine, now: number) => void): void {
		if (this.#disposed) return;
		input(this.#engine, this.#parts.clock.now());
		this.#pump();
	}

	#pump(): void {
		// An output may report an event synchronously; the running loop handles the new outputs after the
		// old.
		if (this.#pumping) return;
		this.#pumping = true;
		try {
			for (let out = this.#engine.nextOutput(); out; out = this.#engine.nextOutput()) {
				this.#carryOut(out);
				out.free();
			}
		} finally {
			this.#pumping = false;
		}
		this.#parts.changed(this.#view);
	}

	#carryOut(out: CoreOutput): void {
		switch (out.kind) {
			case OutputKind.OpenControl:
				this.#openControl(out.text);
				break;
			case OutputKind.CloseControl:
				this.#closeControl();
				break;
			case OutputKind.ArmTimer:
				this.#arm(out.at);
				break;
			case OutputKind.OpenPeer:
				this.#openPeer(out.connection, out.offer);
				break;
			case OutputKind.OpenRelay:
				this.#openRelay(out.connection);
				break;
			case OutputKind.ApplyDescription: {
				const { offer, text } = out;
				this.#queue(out.connection, (peer) => peer.apply(offer, text));
				break;
			}
			case OutputKind.AddCandidate: {
				const address = addressOf(out);
				// A browser may reject one address; the others still work.
				this.#queue(out.connection, (peer) => peer.add(address).catch(() => undefined));
				break;
			}
			case OutputKind.ClosePeer:
				this.#connections.get(out.connection)?.peer.close();
				this.#connections.delete(out.connection);
				break;
			// Signals between browsers are sealed in the room's group.
			case OutputKind.SendDescription:
				this.#room?.tell({
					type: 'description',
					to: out.member,
					negotiation: out.negotiation,
					offer: out.offer,
					sdp: out.text
				});
				break;
			case OutputKind.SendCandidate:
				this.#room?.tell({
					type: 'candidate',
					to: out.member,
					negotiation: out.negotiation,
					...addressOf(out)
				});
				break;
			case OutputKind.PhaseChanged:
				this.#view = {
					...this.#view,
					phase: out.phase,
					controlLost: false,
					unopened: false
				};
				break;
			case OutputKind.PeerChanged:
				this.#view = {
					...this.#view,
					peer: out.peer,
					failure: out.peer === PeerStatus.Connected ? Failure.None : this.#view.failure
				};
				break;
			case OutputKind.JoinFailed:
			case OutputKind.PeerFailed:
				this.#view = { ...this.#view, failure: out.failure };
				break;
			case OutputKind.ControlLost:
				this.#view = { ...this.#view, controlLost: true };
				break;
			case OutputKind.HostAwaited:
				this.#view = { ...this.#view, unopened: true };
				break;
			case OutputKind.Rejected:
				break;
		}
	}

	#openControl(room: string): void {
		const session = ++this.#sessions;
		const alive = () => session === this.#sessions;
		const current = (input: (engine: Engine, now: number) => void) => {
			if (alive()) this.#tell(input);
		};
		const tell = (input: RoomInput) => {
			if (alive()) this.#room?.tell(input);
		};
		const present = () => {
			this.#view = { ...this.#view, others: this.#others.size };
			this.#parts.changed(this.#view);
		};
		this.#room = this.#parts.rooms.open((event) => {
			if (alive()) this.#heardFromRoom(event, tell);
		});
		this.#session = this.#parts.control.open(room, {
			knock: (member) => tell({ type: 'knocked', member }),
			held: () => {
				if (!alive()) return;
				this.#others.clear();
				this.#view = { ...this.#view, knock: null, epoch: null };
				tell({ type: 'joinedWaiting', member: this.#me });
				present();
			},
			replaced: () => {
				if (!alive()) return;
				this.#view = { ...this.#view, problem: 'elsewhere' };
				this.leave();
			},
			// The room usually learns of the removal from the commit before the server reports it. In the
			// other order the stay ends the same way.
			excluded: () => {
				if (!alive()) return;
				this.#view = { ...this.#view, problem: this.#view.problem ?? 'excluded' };
				this.leave();
			},
			opened: (others) => {
				if (!alive()) return;
				for (const other of others) this.#others.add(other);
				tell({ type: 'opened', others });
				present();
			},
			joined: (member, others, gated, relay) => {
				if (!alive()) return;
				if (this.#carried !== null && this.#carried !== relay) {
					this.#view = { ...this.#view, problem: 'changed' };
					this.leave();
					return;
				}
				this.#carried = relay;
				this.#me = member;
				this.#others.clear();
				for (const other of others) this.#others.add(other);
				// A join is a new member at the server: a presentation under the old number is already
				// released, and the current presenter is announced again.
				this.#stopPresenting();
				this.#view = { ...this.#view, controlLost: false, relay, presenter: null };
				// Set first: it decides what the engine connects and how large the group may be.
				if (relay) current((engine, now) => engine.useRelay(now));
				tell({ type: 'group', on: relay });
				// The engine first, so that old connections close before the room sends anything.
				current((engine, now) => engine.controlJoined(now));
				tell(
					gated ? { type: 'joinedWaiting', member } : { type: 'joined', member, others }
				);
				present();
			},
			refused: (reason) => current((engine, now) => engine.controlRefused(now, reason)),
			failed: () => current((engine, now) => engine.controlFailed(now)),
			peerJoined: (member) => {
				if (!alive()) return;
				this.#others.add(member);
				tell({ type: 'peerJoined', member });
				present();
			},
			peerLeft: (member) => {
				if (!alive()) return;
				this.#others.delete(member);
				tell({ type: 'peerLeft', member });
				present();
			},
			passed: (from, data) => tell({ type: 'received', from, data }),
			commit: (epoch, commit) => tell({ type: 'commitHeard', epoch, commit }),
			presenter: (member) => {
				if (!alive()) return;
				// The server names another presenter or none, so this presentation ended.
				if (member !== this.#me) this.#stopPresenting();
				this.#view = { ...this.#view, presenter: member };
				this.#parts.changed(this.#view);
			}
		});
	}

	#closeControl(): void {
		this.#sessions += 1;
		this.#session?.close();
		this.#session = null;
		this.#room?.close();
		this.#room = null;
		this.#others.clear();
		this.#holders.clear();
		this.#carried = null;
		for (const { resolve } of this.#tickets.values()) resolve(null);
		this.#tickets.clear();
		this.#view = {
			...this.#view,
			others: 0,
			secured: null,
			epoch: null,
			knock: null,
			waiting: false,
			relay: false,
			roster: [],
			talk: null,
			hands: []
		};
	}

	#heardFromRoom(event: RoomEvent, tell: (input: RoomInput) => void): void {
		const session = this.#session;
		switch (event.type) {
			case 'send':
				session?.pass(event.to, event.data);
				break;
			case 'claim':
				void session
					?.claim(event.epoch, event.key, event.signature)
					.then((answer) => tell({ type: 'claimAnswered', answer }));
				break;
			case 'commit':
				void session
					?.commit(event.fromEpoch, event.commit, event.nextKey, event.signature)
					.then((answer) => tell({ type: 'commitAnswered', answer }));
				break;
			case 'leaveWelcome':
				void session
					?.leaveWelcome(event.id, event.welcome, event.signature)
					.then((accepted) => tell({ type: 'welcomeLeft', accepted }));
				break;
			case 'fetchWelcome':
				void session
					?.fetchWelcome(event.id)
					.then((welcome) => tell({ type: 'welcomeFetched', welcome }));
				break;
			case 'knock':
				this.#view = {
					...this.#view,
					knock: { member: event.member, name: event.name }
				};
				this.#parts.changed(this.#view);
				break;
			case 'knockGone':
				if (this.#view.knock?.member !== event.member) break;
				this.#view = { ...this.#view, knock: null };
				this.#parts.changed(this.#view);
				break;
			case 'waiting':
				this.#view = { ...this.#view, waiting: true };
				this.#parts.changed(this.#view);
				break;
			case 'gate':
				session?.gate(event.epoch, event.signature);
				break;
			case 'putOut':
				session?.putOut(event.epoch, event.member, event.signature);
				break;
			case 'secured':
				this.#holders.add(event.member);
				this.#view = { ...this.#view, secured: event.member, waiting: false };
				this.#tell((engine, now) => engine.peerSecured(now, event.member, event.offer));
				break;
			case 'unsecured':
				this.#holders.delete(event.member);
				// In a group, a departure can leave no key holder in the call.
				this.#view = {
					...this.#view,
					secured: this.#view.relay ? ([...this.#holders][0] ?? null) : null
				};
				this.#tell((engine, now) => engine.peerUnsecured(now, event.member));
				break;
			case 'heardDescription':
				this.#tell((engine, now) =>
					engine.remoteDescription(
						now,
						event.from,
						event.negotiation,
						event.offer,
						event.sdp
					)
				);
				break;
			case 'heardCandidate':
				this.#tell((engine, now) =>
					engine.remoteCandidate(
						now,
						event.from,
						event.negotiation,
						event.candidate,
						event.mid,
						event.line
					)
				);
				break;
			case 'epoch':
				this.#view = { ...this.#view, epoch: event.epoch };
				this.#parts.changed(this.#view);
				break;
			case 'roster':
				this.#view = { ...this.#view, roster: event.seats };
				this.#parts.changed(this.#view);
				break;
			case 'talk':
				this.#view = { ...this.#view, talk: event.on ? event.leaves : null };
				this.#parts.changed(this.#view);
				break;
			case 'hands':
				this.#view = { ...this.#view, hands: event.leaves };
				this.#parts.changed(this.#view);
				break;
			case 'ticket': {
				const waiting = this.#tickets.get(event.request);
				this.#tickets.delete(event.request);
				if (!waiting) break;
				void (
					session?.relayTicket(event.epoch, waiting.fingerprint, event.signature) ??
					Promise.resolve(null)
				).then(waiting.resolve);
				break;
			}
			case 'ticketRefused':
				this.#tickets.get(event.request)?.resolve(null);
				this.#tickets.delete(event.request);
				break;
			case 'failed':
				this.#view = { ...this.#view, problem: event.problem };
				this.leave();
				break;
		}
	}

	#arm(at: number): void {
		// The engine counts whole milliseconds and timers may fire early, hence the extra one.
		const delay = Math.max(0, Math.ceil(at - this.#parts.clock.now())) + 1;
		const cancel = this.#parts.clock.after(delay, () => {
			this.#timers.delete(cancel);
			this.#tell((engine, now) => engine.tick(now));
		});
		this.#timers.add(cancel);
	}

	#openPeer(connection: number, offerer: boolean): void {
		const broken = () => this.#tell((engine, now) => engine.mediaFailed(now, connection));
		let peer: Peer;
		try {
			const servers = this.#session?.ice() ?? Promise.resolve([]);
			const hooks: PeerHooks = {
				description: (offer, sdp) =>
					this.#tell((engine, now) =>
						engine.localDescription(now, connection, offer, sdp)
					),
				address: ({ candidate, mid, line }) =>
					this.#tell((engine, now) =>
						engine.localCandidate(now, connection, candidate, mid, line)
					),
				connected: () =>
					this.#tell((engine, now) => engine.mediaConnected(now, connection)),
				interrupted: () =>
					this.#tell((engine, now) => engine.mediaInterrupted(now, connection)),
				failed: broken
			};
			peer = this.#parts.peers.open(offerer, hooks, servers);
			// A connection made while presenting shows the track too.
			const screen = this.#screen;
			if (screen) void peer.screen(screen).catch(() => undefined);
		} catch {
			broken();
			return;
		}
		this.#connections.set(connection, { peer, queue: Promise.resolve() });
		if (offerer) this.#queue(connection, (opened) => opened.offer());
	}

	/** Opens the relay connection, in place of one per member. */
	#openRelay(connection: number): void {
		const broken = () => this.#tell((engine, now) => engine.mediaFailed(now, connection));
		let relay: RelayPeer;
		try {
			const peers = this.#parts.peers;
			if (!peers.relay) throw new Error('no relay here');
			relay = peers.relay({
				ticket: (fingerprint) => this.#ticket(connection, fingerprint),
				connected: () =>
					this.#tell((engine, now) => engine.mediaConnected(now, connection)),
				interrupted: () =>
					this.#tell((engine, now) => engine.mediaInterrupted(now, connection)),
				failed: broken
			});
		} catch {
			broken();
			return;
		}
		const nothing = () => Promise.resolve();
		const peer: Peer = {
			offer: nothing,
			apply: nothing,
			add: nothing,
			picture: (track) => relay.picture(track),
			sound: (track) => relay.sound(track),
			screen: (track) => relay.screen(track),
			keyFrames: () => relay.keyFrames(),
			close: () => {
				relay.close();
				for (const [request, waiting] of this.#tickets) {
					if (waiting.connection !== connection) continue;
					waiting.resolve(null);
					this.#tickets.delete(request);
				}
			}
		};
		this.#connections.set(connection, { peer, queue: Promise.resolve() });
		const screen = this.#screen;
		if (screen) this.#queue(connection, (open) => open.screen(screen));
	}

	/** Has the room sign a ticket request and the control plane issue the ticket. */
	#ticket(connection: number, fingerprint: Uint8Array): Promise<RelayTicket | null> {
		const room = this.#room;
		if (!room) return Promise.resolve(null);
		return new Promise((resolve) => {
			const request = ++this.#requests;
			this.#tickets.set(request, { connection, fingerprint, resolve });
			room.tell({ type: 'ticket', request, fingerprint });
		});
	}

	#queue(connection: number, step: (peer: Peer) => Promise<void>): void {
		const entry = this.#connections.get(connection);
		if (!entry) return;
		entry.queue = entry.queue
			.then(() =>
				this.#connections.get(connection) === entry ? step(entry.peer) : undefined
			)
			.catch(() => this.#tell((engine, now) => engine.mediaFailed(now, connection)));
	}
}

function addressOf(out: CoreOutput): Address {
	return { candidate: out.text, mid: out.mid ?? null, line: out.line ?? null };
}
