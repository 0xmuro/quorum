// SPDX-License-Identifier: AGPL-3.0-only

// Test support: a fake control plane with the delivery service rules (signatures are tested by the
// server), and rooms of the real module in this realm. Load the modules first
// (lib/core/testing.ts).

import type { Clock, Control, ControlEvents, Rooms } from '#lib/call/host.ts';
import { loadRoomForTests } from '#lib/core/testing.ts';
import { RoomMember } from '#lib/core/room-pkg/quorum_room.js';
import { RoomDriver } from './driver.ts';

export function fakeClock() {
	let now = 1_000.25;
	let timers: { due: number; run: () => void }[] = [];
	const clock: Clock = {
		now: () => now,
		after(ms, run) {
			const timer = { due: now + ms, run };
			timers.push(timer);
			return () => (timers = timers.filter((t) => t !== timer));
		}
	};
	const advance = (ms: number) => {
		now += ms;
		const due = timers.filter((t) => t.due <= now);
		timers = timers.filter((t) => t.due > now);
		for (const timer of due) timer.run();
	};
	return { clock, advance, waiting: () => timers.length };
}

/** Lets promises and messages drain. */
export async function settle() {
	for (let i = 0; i < 100; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
}

const same = (a: Uint8Array, b: Uint8Array) =>
	a.length === b.length && a.every((x, i) => x === b[i]);

/**
 * One room as the control plane keeps it, with messages delivered later in order. A closed
 * room takes `organizer.control` as its organizer.
 */
export function fakeService(
	options: { silent?: boolean; refuse?: string; closed?: boolean; relay?: boolean } = {}
) {
	const members = new Map<number, ControlEvents>();
	const welcomes = new Map<string, Uint8Array>();
	let numbered = 0;
	let key: Uint8Array | null = null;
	let epoch = 0;
	/** Members that signed with the epoch key. */
	const holders = new Set<number>();
	/** A member asked to hold newcomers, who are told of nobody. */
	let gated = options.closed === true;
	let organizer = 0;
	/** The presenter: one at a time, in a closed room the organizer. */
	let presenter: number | null = null;
	const tellPresenter = () => {
		const who = presenter;
		for (const member of seenByAll()) later(() => members.get(member)?.presenter(who));
	};
	const knockers = new Set<number>();
	const seenByAll = () => [...members.keys()].filter((member) => !knockers.has(member));
	/** Everything the server received. */
	const seen: Uint8Array[] = [];
	/** Relay ticket requests as signed. */
	const tickets: { epoch: number; fingerprint: Uint8Array; signature: Uint8Array }[] = [];
	const later = (run: () => void) => queueMicrotask(run);
	let closed = 0;
	/** Removal requests with epoch, and members removed. */
	const putOutAsked: { epoch: number; member: number }[] = [];
	const putOut: number[] = [];
	const connect = (hosts: boolean): Control => ({
		open(_room, events) {
			let mine = 0;
			later(() => {
				if (options.silent) return;
				if (options.refuse) return events.refused(options.refuse);
				mine = ++numbered;
				const number = mine;
				if (hosts) organizer = number;
				if (gated && !hosts) {
					knockers.add(number);
					for (const member of holders) later(() => members.get(member)?.knock(number));
					members.set(number, events);
					return events.joined(number, [], true, options.relay === true);
				}
				const others = seenByAll();
				for (const other of others) later(() => members.get(other)?.peerJoined(number));
				members.set(number, events);
				events.joined(number, others, false, options.relay === true);
				const showing = presenter;
				if (showing !== null) later(() => events.presenter(showing));
			});
			return {
				pass(to, data) {
					seen.push(data);
					const from = mine;
					later(() => members.get(to)?.passed(from, data));
				},
				claim(at, offered) {
					if (key === null) {
						if (options.closed && mine !== organizer) return Promise.resolve('refused');
						key = offered;
						epoch = at;
						holders.clear();
						holders.add(mine);
						if (mine === organizer) {
							for (const waiting of knockers) later(() => events.knock(waiting));
						}
						return Promise.resolve('accepted');
					}
					const held = same(key, offered) && epoch === at;
					if (held) holders.add(mine);
					if (held && knockers.delete(mine)) {
						const number = mine;
						const others = seenByAll().filter((member) => member !== number);
						for (const other of others) {
							later(() => members.get(other)?.peerJoined(number));
						}
						later(() => events.opened(others));
					}
					return Promise.resolve(held ? 'accepted' : 'behind');
				},
				commit(from, commit, next) {
					seen.push(commit);
					if (key === null) return Promise.resolve('unclaimed');
					if (from !== epoch) return Promise.resolve('behind');
					key = next;
					epoch += 1;
					holders.clear();
					holders.add(mine);
					const at = epoch;
					for (const [member, other] of members) {
						if (member !== mine) later(() => other.commit(at, commit));
					}
					return Promise.resolve('accepted');
				},
				leaveWelcome(id, welcome) {
					seen.push(welcome);
					welcomes.set(id.join(), welcome);
					return Promise.resolve(true);
				},
				fetchWelcome(id) {
					const welcome = welcomes.get(id.join()) ?? null;
					welcomes.delete(id.join());
					return Promise.resolve(welcome);
				},
				gate() {
					gated = true;
				},
				ice: () => Promise.resolve([]),
				present(on) {
					// As the control plane: `busy`, `not_organizer`, `not_inside`; repeating changes nothing.
					if (!members.has(mine) || knockers.has(mine))
						return Promise.resolve('not_inside');
					if (!on) {
						if (presenter === mine) {
							presenter = null;
							tellPresenter();
						}
						return Promise.resolve('ok');
					}
					if (presenter === mine) return Promise.resolve('ok');
					if (presenter !== null) return Promise.resolve('busy');
					if (options.closed && mine !== organizer)
						return Promise.resolve('not_organizer');
					presenter = mine;
					tellPresenter();
					return Promise.resolve('ok');
				},
				relayTicket(at, fingerprint, signature) {
					// As the control plane: a request for another epoch gets `stale_epoch`.
					tickets.push({ epoch: at, fingerprint, signature });
					const good = options.relay === true && key !== null && at === epoch;
					return Promise.resolve(
						good ? { ticket: 'T'.repeat(214), relay: 'ab'.repeat(16) } : null
					);
				},
				putOut(at, member) {
					putOutAsked.push({ epoch: at, member });
					// As `Room.put_out`: current epoch only, in a closed room only by the organizer, never
					// oneself.
					if (key === null || at !== epoch || member === mine || !members.has(member))
						return;
					if (options.closed && mine !== organizer) return;
					const removed = members.get(member);
					members.delete(member);
					holders.delete(member);
					knockers.delete(member);
					putOut.push(member);
					for (const other of seenByAll())
						later(() => members.get(other)?.peerLeft(member));
					if (presenter === member) {
						presenter = null;
						tellPresenter();
					}
					later(() => removed?.excluded());
				},
				close() {
					closed += 1;
					if (!members.delete(mine)) return;
					holders.delete(mine);
					knockers.delete(mine);
					for (const other of seenByAll()) {
						later(() => members.get(other)?.peerLeft(mine));
					}
					if (presenter === mine) {
						presenter = null;
						tellPresenter();
					}
					if (options.closed) {
						if (mine !== organizer) return;
						key = null;
						organizer = 0;
						holders.clear();
						for (const [member, left] of members) {
							knockers.add(member);
							later(() => left.held());
						}
						return;
					}
					if (holders.size > 0) return;
					key = null;
					gated = false;
					for (const waiting of knockers) {
						knockers.delete(waiting);
						const others = seenByAll().filter((member) => member !== waiting);
						later(() => members.get(waiting)?.opened(others));
					}
				}
			};
		}
	});
	const control = connect(false);
	return {
		control,
		organizer: connect(true),
		seen,
		tickets,
		putOut,
		putOutAsked,
		closed: () => closed
	};
}

/** Real-module rooms for the stays of a page that opened `fragment`. */
export function localRooms(
	fragment: () => string,
	clock: Clock,
	{ seed = crypto.getRandomValues(new Uint8Array(32)), name = 'tester' } = {}
) {
	const memory = loadRoomForTests();
	const made: RoomMember[] = [];
	const rooms: Rooms = {
		open(events) {
			const member = new RoomMember(fragment(), 0x0004, seed, name);
			made.push(member);
			let open = true;
			const driver = new RoomDriver(member, clock, (event) =>
				queueMicrotask(() => {
					if (open) events(event);
				})
			);
			return {
				tell: (input) =>
					queueMicrotask(() => {
						if (open) driver.handle(input);
					}),
				close() {
					open = false;
					driver.close();
				}
			};
		}
	};
	/** Room of the latest stay. */
	const latest = () => {
		const room = made.at(-1);
		if (!room) throw new Error('no stay yet');
		return room;
	};
	return { rooms, latest, memory };
}
