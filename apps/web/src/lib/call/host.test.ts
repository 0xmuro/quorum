// SPDX-License-Identifier: AGPL-3.0-only

// The host over the real WebAssembly modules of page and room, with a fake control plane, browser
// and clock.

import { beforeAll, describe, expect, it } from 'vitest';
import { loadCoreForTests } from '#lib/core/testing.ts';
import { CallPhase, Failure, Invitation, PeerStatus } from '#lib/core/pkg/quorum.js';
import { fakeClock, fakeService, localRooms, settle } from '#lib/room/testing.ts';
import {
	CallHost,
	type ControlEvents,
	type PeerHooks,
	type Peers,
	type RelayHooks
} from './host.ts';
import { newOrganizer } from './organizer.ts';

beforeAll(() => {
	loadCoreForTests();
});

function invitation() {
	const made = Invitation.fromRandom(crypto.getRandomValues(new Uint8Array(48)));
	return { room: made.room(), fragment: made.fragment() };
}

/** Browser connections that connect once both descriptions are set. */
function fakePeers(fault: 'none' | 'open' | 'apply' | 'address' | 'picture' | 'sound' = 'none') {
	const log: string[] = [];
	/** Hooks of the last opened connection, and the ICE servers of each. */
	const seen: { hooks: PeerHooks | null; servers: Promise<RTCIceServer[]>[] } = {
		hooks: null,
		servers: []
	};
	/** Relay connections with what each received and did. */
	const relays: { hooks: RelayHooks; closed: boolean; tickets: string[] }[] = [];
	const peers: Peers = {
		// Like a browser: requests a ticket for its certificate and connects once it has one.
		relay(hooks) {
			const made = { hooks, closed: false, tickets: [] as string[] };
			relays.push(made);
			void hooks.ticket(new Uint8Array(32).fill(5)).then((pass) => {
				if (made.closed) return;
				if (!pass) return hooks.failed();
				made.tickets.push(pass.ticket);
				hooks.connected();
			});
			return {
				picture: () => Promise.resolve(),
				sound: () => Promise.resolve(),
				keyFrames: () => Promise.resolve(0),
				screen: (track) => {
					log.push(`relay screen ${track ? track.id : 'none'}`);
					return Promise.resolve();
				},
				close() {
					made.closed = true;
				}
			};
		},
		open(offerer, hooks, servers) {
			if (fault === 'open') throw new Error('no connection here');
			seen.hooks = hooks;
			seen.servers.push(servers);
			log.push(`open ${offerer ? 'offering' : 'answering'}`);
			const describe = (offer: boolean) => {
				hooks.description(offer, offer ? 'v=0 secret-offer' : 'v=0 secret-answer');
				hooks.address({ candidate: 'candidate:secret-address', mid: '0', line: 0 });
			};
			// As with browser promises, failing work rejects.
			const attempt = (work: () => void) => new Promise<void>((resolve) => resolve(work()));
			return {
				offer: () => attempt(() => describe(true)),
				apply: (offer, sdp) =>
					attempt(() => {
						if (fault === 'apply') throw new Error('unusable');
						log.push(`apply ${sdp}`);
						if (offer) describe(false);
						hooks.connected();
					}),
				add: (address) =>
					attempt(() => {
						if (fault === 'address') throw new Error('unusable address');
						log.push(`add ${address.candidate}`);
					}),
				picture: (track) =>
					attempt(() => {
						if (fault === 'picture') throw new Error('the picture cannot be changed');
						log.push(`picture ${track.id}`);
					}),
				sound: (track) =>
					attempt(() => {
						if (fault === 'sound') throw new Error('the sound cannot be changed');
						log.push(`sound ${track.id}`);
					}),
				keyFrames: () => Promise.resolve(0),
				screen: (track) =>
					attempt(() => {
						log.push(`screen ${track ? track.id : 'none'}`);
					}),
				close() {
					log.push('close');
				}
			};
		}
	};
	return { peers, log, seen, relays };
}

/** A tab that opened the link. */
function tab(
	service: ReturnType<typeof fakeService>,
	link: { room: string; fragment: string },
	fault?: Parameters<typeof fakePeers>[0],
	who?: { seed?: Uint8Array<ArrayBuffer>; name?: string },
	control = service.control
) {
	const time = fakeClock();
	const browser = fakePeers(fault);
	const rooms = localRooms(() => link.fragment, time.clock, who);
	let heard: ControlEvents | null = null;
	const host = new CallHost({
		control: {
			open(room, events) {
				heard = events;
				return control.open(room, events);
			}
		},
		rooms: rooms.rooms,
		peers: browser.peers,
		clock: time.clock,
		changed: () => undefined
	});
	const replacedByServer = () => heard?.replaced();
	/** What the server says to this tab, so a test can say otherwise. */
	const server = () => heard;
	return {
		host,
		time,
		browser,
		rooms,
		replacedByServer,
		server,
		join: () => host.join(link.room)
	};
}

/** Two tabs in one room, joined in order. */
async function two(fault?: Parameters<typeof fakePeers>[0]) {
	const service = fakeService();
	const link = invitation();
	const [a, b] = [tab(service, link), tab(service, link, fault)];
	a.join();
	await settle();
	b.join();
	await settle();
	return { service, link, a, b };
}

const connected = {
	phase: CallPhase.InCall,
	peer: PeerStatus.Connected,
	failure: Failure.None,
	problem: null,
	epoch: 1
};

describe('two tabs that opened one link', () => {
	it('agree on keys, connect with the first one offering, and notice a leave', async () => {
		const { service, a, b } = await two();
		expect(a.host.view).toMatchObject(connected);
		expect(b.host.view).toMatchObject(connected);
		expect(a.browser.log).toEqual([
			'open offering',
			'apply v=0 secret-answer',
			'add candidate:secret-address'
		]);
		expect(b.browser.log).toEqual([
			'open answering',
			'apply v=0 secret-offer',
			'add candidate:secret-address'
		]);
		// The server carried everything and read nothing.
		const carried = service.seen.map((bytes) => new TextDecoder('latin1').decode(bytes));
		expect(carried.length).toBeGreaterThan(4);
		for (const bytes of carried) expect(bytes).not.toMatch(/secret-|v=0|candidate:/);

		b.host.leave();
		await settle();
		expect(b.host.view).toMatchObject({ phase: CallPhase.Idle, epoch: null, secured: null });
		expect(b.browser.log.at(-1)).toBe('close');
		expect(a.host.view).toMatchObject({ phase: CallPhase.InCall, peer: PeerStatus.Alone });
		expect(a.browser.log.at(-1)).toBe('close');
	});

	it('are not locked out by a reload', async () => {
		const { service, link, a, b } = await two();
		b.host.dispose();
		const again = tab(service, link);
		again.join();
		await settle();
		expect(again.host.view).toMatchObject({ peer: PeerStatus.Connected, epoch: 2 });
		expect(a.host.view).toMatchObject({ peer: PeerStatus.Connected, epoch: 2 });
	});

	it('keep the room when one puts the other out, and from then on a person lets in', async () => {
		const { service, link, a, b } = await two();
		a.host.exclude();
		await settle();
		expect(b.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'excluded' });
		// The remaining member stays in the room with nobody to agree keys with.
		expect(a.host.view).toMatchObject({
			phase: CallPhase.InCall,
			peer: PeerStatus.Alone,
			problem: null,
			secured: null,
			others: 0
		});

		const guest = tab(service, link, undefined, { name: 'Carol' });
		guest.join();
		await settle();
		expect(guest.host.view).toMatchObject({ waiting: true, secured: null, others: 0 });
		expect(a.host.view.knock?.name).toBe('Carol');
		a.host.answerKnock(true);
		await settle();
		expect(a.host.view.knock).toBeNull();
		expect(guest.host.view).toMatchObject({ peer: PeerStatus.Connected, waiting: false });
		expect(a.host.view).toMatchObject({ peer: PeerStatus.Connected, others: 1 });
	});

	it('say so to one who is not let in, and let one back who was in the room', async () => {
		const { service, link, a } = await two();
		a.host.exclude();
		await settle();
		const stranger = tab(service, link);
		stranger.join();
		await settle();
		a.host.answerKnock(false);
		await settle();
		expect(stranger.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'declined' });

		// A reloaded tab has its key, so nobody is asked.
		const who = { seed: new Uint8Array(32).fill(7), name: 'Dan' };
		const dan = tab(service, link, undefined, who);
		dan.join();
		await settle();
		a.host.answerKnock(true);
		await settle();
		dan.host.dispose();
		await settle();
		const again = tab(service, link, undefined, who);
		again.join();
		await settle();
		expect(a.host.view.knock).toBeNull();
		expect(again.host.view).toMatchObject({ peer: PeerStatus.Connected, problem: null });
	});

	it('renew their keys after a while without ending the call', async () => {
		const { a, b } = await two();
		a.time.advance(600_002);
		await settle();
		expect(a.host.view).toMatchObject({ peer: PeerStatus.Connected, epoch: 2 });
		expect(b.host.view).toMatchObject({ peer: PeerStatus.Connected, epoch: 2 });
		expect(a.browser.log.filter((line) => line === 'close')).toEqual([]);
	});

	it('send another picture on the connection they have, and on none after leaving', async () => {
		const { a, b } = await two();
		const blank = { id: 'blank' } as unknown as MediaStreamTrack;
		await a.host.picture(blank);
		expect(a.browser.log.at(-1)).toBe('picture blank');
		expect(b.browser.log).not.toContain('picture blank');

		a.host.leave();
		await settle();
		const before = a.browser.log.length;
		await a.host.picture(blank);
		expect(a.browser.log).toHaveLength(before);
	});

	it('take a picture that cannot be changed for a connection that failed', async () => {
		const { b } = await two('picture');
		const opened = () => b.browser.log.filter((line) => line.startsWith('open')).length;
		expect(opened()).toBe(1);
		await b.host.picture({ id: 'blank' } as unknown as MediaStreamTrack);
		await settle();
		// The engine replaces the connection, and the new one takes the current picture.
		expect(b.browser.log).toContain('close');
		expect(opened()).toBe(2);
	});

	it('present one at a time: the screen goes on the connection, the other is told busy', async () => {
		const { a, b } = await two();
		const screen = { id: 'screen' } as unknown as MediaStreamTrack;
		expect(await a.host.present(screen)).toBe('ok');
		await settle();
		expect(a.browser.log.at(-1)).toBe('screen screen');
		expect(a.host.view).toMatchObject({ presenting: true });
		expect(b.host.view.presenter).toBe(a.host.view.presenter);
		expect(b.host.view.presenter).not.toBeNull();
		expect(await b.host.present({ id: 'mine' } as unknown as MediaStreamTrack)).toBe('busy');
		expect(b.browser.log).not.toContain('screen mine');
		expect(await a.host.present(null)).toBe('ok');
		await settle();
		expect(a.browser.log.at(-1)).toBe('screen none');
		expect(b.host.view.presenter).toBeNull();
		expect(await b.host.present({ id: 'mine' } as unknown as MediaStreamTrack)).toBe('ok');
	});

	it('stop presenting when the server says another member presents, or nobody', async () => {
		const { a } = await two();
		expect(await a.host.present({ id: 'screen' } as unknown as MediaStreamTrack)).toBe('ok');
		await settle();
		a.server()?.presenter(99);
		await settle();
		expect(a.host.view).toMatchObject({ presenting: false, presenter: 99 });
		expect(a.browser.log.at(-1)).toBe('screen none');
	});

	it('show what they present on a connection made while they present', async () => {
		const { b } = await two('picture');
		expect(await b.host.present({ id: 'screen' } as unknown as MediaStreamTrack)).toBe('ok');
		await settle();
		// A replaced connection shows the current screen.
		await b.host.picture({ id: 'blank' } as unknown as MediaStreamTrack);
		await settle();
		const reopened = b.browser.log.lastIndexOf('open answering');
		expect(reopened).toBeGreaterThan(0);
		expect(b.browser.log.slice(reopened)).toContain('screen screen');
	});

	it('send another sound the way they send another picture, and on none after leaving', async () => {
		const { a, b } = await two();
		const chosen = { id: 'chosen-microphone' } as unknown as MediaStreamTrack;
		await a.host.sound(chosen);
		expect(a.browser.log.at(-1)).toBe('sound chosen-microphone');
		// Sending on one connection does not concern the other member.
		expect(b.browser.log).not.toContain('sound chosen-microphone');
		// Audio and video are separate; changing one leaves the other.
		expect(a.browser.log).not.toContain('picture chosen-microphone');

		a.host.leave();
		await settle();
		const before = a.browser.log.length;
		await a.host.sound(chosen);
		expect(a.browser.log).toHaveLength(before);
	});

	it('take a sound that cannot be changed for a connection that failed', async () => {
		const { b } = await two('sound');
		const opened = () => b.browser.log.filter((line) => line.startsWith('open')).length;
		expect(opened()).toBe(1);
		await b.host.sound({ id: 'chosen-microphone' } as unknown as MediaStreamTrack);
		await settle();
		// The engine replaces the connection, and the new one takes the current audio.
		expect(b.browser.log).toContain('close');
		expect(opened()).toBe(2);
	});

	it('connect anew by themselves when the way between them is lost', async () => {
		const { a, b } = await two();
		const opened = () => a.browser.log.filter((line) => line.startsWith('open')).length;
		expect(opened()).toBe(1);

		// Lost and recovered: nothing is replaced.
		a.browser.seen.hooks!.interrupted();
		expect(a.host.view.peer).toBe(PeerStatus.Connecting);
		a.browser.seen.hooks!.connected();
		expect(a.host.view.peer).toBe(PeerStatus.Connected);
		a.time.advance(5_002);
		await settle();
		expect(opened()).toBe(1);

		// Lost longer than the engine waits: the offerer starts a new connection.
		a.browser.seen.hooks!.interrupted();
		a.time.advance(5_002);
		await settle();
		expect(opened()).toBe(2);
		expect(a.host.view).toMatchObject({ peer: PeerStatus.Connected, failure: Failure.None });
		expect(b.host.view).toMatchObject({ peer: PeerStatus.Connected, failure: Failure.None });
		expect(b.browser.log.filter((line) => line.startsWith('open'))).toHaveLength(2);
		// Each connection asked the server anew for ICE servers.
		expect(a.browser.seen.servers).toHaveLength(2);
		await expect(a.browser.seen.servers[1]).resolves.toEqual([]);
	});

	it('stay connected when a browser refuses an address', async () => {
		const { b } = await two('address');
		expect(b.host.view.peer).toBe(PeerStatus.Connected);
	});
});

/** A closed room as the page creates one, with the browser's key for the organizer. */
async function closedRoom() {
	const organizer = await newOrganizer();
	const random = crypto.getRandomValues(new Uint8Array(48));
	const made = Invitation.closedFromRandom(random, organizer.publicKey);
	const link = { room: made.room(), fragment: made.fragment() };
	const service = fakeService({ closed: true });
	const hosting = () =>
		tab(service, link, undefined, { seed: organizer.seed, name: 'Ann' }, service.organizer);
	return { service, link, hosting };
}

describe('a closed room', () => {
	it('keeps a guest until the organizer, whose key the browser made, lets it in', async () => {
		const { service, link, hosting } = await closedRoom();
		const guest = tab(service, link, undefined, { name: 'Bob' });
		guest.join();
		await settle();
		expect(guest.host.view).toMatchObject({ waiting: true, epoch: null, others: 0 });

		const ann = hosting();
		ann.join();
		await settle();
		// The room worker's module accepted the browser key as the one the link names.
		expect(ann.host.view).toMatchObject({ waiting: false, epoch: 0 });
		expect(ann.host.view.knock?.name).toBe('Bob');
		ann.host.answerKnock(true);
		await settle();
		expect(ann.host.view).toMatchObject({ peer: PeerStatus.Connected, epoch: 1 });
		expect(guest.host.view).toMatchObject({ peer: PeerStatus.Connected, waiting: false });

		ann.host.leave();
		await settle();
		expect(guest.host.view).toMatchObject({
			phase: CallPhase.InCall,
			peer: PeerStatus.Alone,
			waiting: true,
			secured: null,
			epoch: null,
			others: 0
		});
		expect(guest.browser.log.at(-1)).toBe('close');

		const back = hosting();
		back.join();
		await settle();
		back.host.answerKnock(true);
		await settle();
		expect(guest.host.view).toMatchObject({ peer: PeerStatus.Connected, problem: null });
	});

	it('ends a tab whose place the organizer took elsewhere', async () => {
		const { hosting } = await closedRoom();
		const first = hosting();
		first.join();
		await settle();
		first.replacedByServer();
		await settle();
		expect(first.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'elsewhere' });
	});
});

describe('when something does not work', () => {
	it('says that a connection cannot be made, after trying more than once', async () => {
		for (const fault of ['open', 'apply'] as const) {
			const { a, b } = await two(fault);
			// The offerer's timer notices an unanswered offer.
			for (let round = 0; round < 2; round += 1) {
				a.time.advance(20_002);
				await settle();
			}
			expect(b.host.view, fault).toMatchObject({
				phase: CallPhase.InCall,
				peer: PeerStatus.Alone,
				failure: Failure.MediaFailed
			});
		}
	});

	it('says that nobody let us in', async () => {
		const service = fakeService();
		const link = invitation();
		// A member that answers nothing.
		service.control.open(link.room, {
			joined: () => undefined,
			knock: () => undefined,
			held: () => undefined,
			replaced: () => undefined,
			excluded: () => undefined,
			opened: () => undefined,
			refused: () => undefined,
			failed: () => undefined,
			peerJoined: () => undefined,
			peerLeft: () => undefined,
			passed: () => undefined,
			commit: () => undefined,
			presenter: () => undefined
		});
		await settle();
		const side = tab(service, link);
		side.join();
		await settle();
		expect(side.host.view).toMatchObject({ phase: CallPhase.InCall, others: 1, secured: null });
		side.time.advance(30_002);
		await settle();
		expect(side.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'noAnswer' });
	});

	it('gives up a join nobody answers, on the engine clock', async () => {
		const service = fakeService({ silent: true });
		const side = tab(service, invitation());
		side.join();
		await settle();
		side.time.advance(10_000);
		expect(side.host.view.phase).toBe(CallPhase.Joining);
		side.time.advance(2);
		expect(side.host.view).toMatchObject({
			phase: CallPhase.Idle,
			failure: Failure.JoinTimedOut
		});
		expect(service.closed()).toBe(1);
	});

	it('waits for a room nobody has opened, and says so', async () => {
		const a = tab(fakeService({ silent: true }), invitation());
		a.join();
		await settle();
		a.server()?.refused('not_founded');
		await settle();
		expect(a.host.view).toMatchObject({
			phase: CallPhase.Joining,
			failure: Failure.None,
			unopened: true
		});
		a.server()?.joined(1, [], false, false);
		await settle();
		expect(a.host.view).toMatchObject({ phase: CallPhase.InCall, unopened: false });
	});

	it('passes a refusal on', async () => {
		const side = tab(fakeService({ refuse: 'room_full' }), invitation());
		side.join();
		await settle();
		expect(side.host.view).toMatchObject({ phase: CallPhase.Idle, failure: Failure.RoomFull });
	});

	it('refuses text that is not a room id', () => {
		const side = tab(fakeService(), invitation());
		expect(() => side.host.join('nonsense')).toThrow();
	});

	it('is silent after it is disposed of', async () => {
		const service = fakeService();
		const side = tab(service, invitation());
		side.join();
		side.host.dispose();
		await settle();
		side.time.advance(60_000);
		expect(side.time.waiting()).toBe(0);
		expect(service.closed()).toBe(1);
	});
});

describe('a call that a relay carries', () => {
	async function group(n: number) {
		const service = fakeService({ relay: true });
		const link = invitation();
		const tabs = [];
		for (let at = 0; at < n; at += 1) {
			const next = tab(service, link, undefined, { name: `Member ${at + 1}` });
			next.join();
			await settle();
			tabs.push(next);
		}
		return { service, link, tabs };
	}

	it('connects each tab once, to the relay, with a ticket the room signed, however many are in it', async () => {
		const { service, tabs } = await group(3);
		for (const one of tabs) {
			expect(one.host.view).toMatchObject({ relay: true, peer: PeerStatus.Connected });
			expect(one.browser.relays).toHaveLength(1);
			expect(one.browser.relays[0].tickets).toHaveLength(1);
			// Tabs connect only to the relay.
			expect(one.browser.log.filter((line) => line.startsWith('open'))).toEqual([]);
		}
		// Each requested a ticket with its epoch, certificate and 64-byte delivery signature.
		expect(service.tickets.length).toBeGreaterThanOrEqual(3);
		for (const ticket of service.tickets) {
			expect(ticket.fingerprint).toEqual(new Uint8Array(32).fill(5));
			expect(ticket.signature).toHaveLength(64);
			expect(ticket.epoch).toBeGreaterThan(0);
		}
	});

	it('shows each tab who is in the group, by name and by the leaf their frames name', async () => {
		const { tabs } = await group(3);
		await settle();
		for (const one of tabs) {
			const roster = one.host.view.roster;
			expect(roster.map((seat) => seat.name).sort()).toEqual([
				'Member 1',
				'Member 2',
				'Member 3'
			]);
			expect(roster.filter((seat) => seat.own)).toHaveLength(1);
			expect(new Set(roster.map((seat) => seat.leaf)).size).toBe(3);
		}
	});

	it('goes on for those who stay when one leaves, and lets go of the relay when the last of the others is gone', async () => {
		const { tabs } = await group(3);
		const [a, b, c] = tabs;
		c.host.leave();
		await settle();
		for (const one of [a, b]) {
			expect(one.host.view).toMatchObject({ peer: PeerStatus.Connected });
			expect(one.browser.relays).toHaveLength(1);
			expect(one.browser.relays[0].closed).toBe(false);
		}
		expect(a.host.view.roster).toHaveLength(2);
		b.host.leave();
		await settle();
		expect(a.host.view).toMatchObject({ peer: PeerStatus.Alone, phase: CallPhase.InCall });
		expect(a.browser.relays[0].closed).toBe(true);
	});

	it('puts a member of the group out by the number the server gave it', async () => {
		const { service, tabs } = await group(3);
		const [a, b, c] = tabs;
		const victim = a.host.view.roster.find((seat) => seat.name === 'Member 3');
		expect(victim?.member).not.toBeNull();
		a.host.excludeMember(victim?.member ?? 0);
		await settle();
		expect(c.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'excluded' });
		expect(a.host.view).toMatchObject({ phase: CallPhase.InCall, peer: PeerStatus.Connected });
		expect(b.host.view).toMatchObject({ phase: CallPhase.InCall, peer: PeerStatus.Connected });
		expect(a.host.view.roster).toHaveLength(2);
		// The server is also asked to remove the member, on the group's signature; it had already left.
		expect(service.putOutAsked).toEqual([{ epoch: a.host.view.epoch, member: victim?.member }]);
	});

	it('connects everybody who comes at once, though the epoch moves on under their first tickets', async () => {
		const service = fakeService({ relay: true });
		const link = invitation();
		const first = tab(service, link, undefined, { name: 'First' });
		first.join();
		await settle();
		const crowd = ['B', 'C', 'D', 'E'].map((name) => tab(service, link, undefined, { name }));
		for (const one of crowd) one.join();
		// Newcomers retry every 2 s while the member asked admits another, so time passes for all.
		for (let second = 0; second < 12; second += 1) {
			for (const one of [first, ...crowd]) one.time.advance(1_000);
			await settle();
		}
		for (const one of [first, ...crowd]) {
			expect(one.host.view.peer, one.host.view.roster.find((s) => s.own)?.name).toBe(
				PeerStatus.Connected
			);
		}
		// One ticket per first connection; none was remade.
		expect([first, ...crowd].map((one) => one.browser.relays.length)).toEqual([1, 1, 1, 1, 1]);
	});

	it('ends the stay when the server comes back carrying the call another way', async () => {
		const { tabs } = await group(2);
		const [a, b] = tabs;
		expect(a.host.view).toMatchObject({ relay: true, peer: PeerStatus.Connected });
		const me = a.host.view.roster.find((seat) => seat.own)?.member ?? 0;
		const other = b.host.view.roster.find((seat) => seat.own)?.member ?? 0;
		// The control connection is restored on a node without a relay.
		a.server()?.joined(me, [other], false, false);
		await settle();
		expect(a.host.view).toMatchObject({ phase: CallPhase.Idle, problem: 'changed' });
		expect(a.browser.relays[0].closed).toBe(true);
	});

	it('goes on when the server comes back carrying the call the same way', async () => {
		const { tabs } = await group(2);
		const [a, b] = tabs;
		const me = a.host.view.roster.find((seat) => seat.own)?.member ?? 0;
		const other = b.host.view.roster.find((seat) => seat.own)?.member ?? 0;
		a.server()?.joined(me, [other], false, true);
		await settle();
		expect(a.host.view.problem).toBeNull();
		expect(a.host.view.phase).toBe(CallPhase.InCall);
	});

	it('makes the connection again when the relay gives no ticket', async () => {
		const service = fakeService({ relay: true });
		// A control plane that refuses tickets (no longer the room's, or no relay).
		const refusing = {
			open(room: string, events: ControlEvents) {
				const session = service.control.open(room, events);
				return { ...session, relayTicket: () => Promise.resolve(null) };
			}
		};
		const link = invitation();
		const a = tab(service, link, undefined, { name: 'A' }, refusing);
		a.join();
		await settle();
		const b = tab(service, link, undefined, { name: 'B' }, refusing);
		b.join();
		await settle();
		expect(a.browser.relays.length).toBeGreaterThanOrEqual(2);
		expect(a.browser.relays.every((one) => one.tickets.length === 0)).toBe(true);
	});
});

describe('the word and the hand in a closed room of a group', () => {
	async function talkRoom() {
		const organizer = await newOrganizer();
		const random = crypto.getRandomValues(new Uint8Array(48));
		const made = Invitation.closedFromRandom(random, organizer.publicKey);
		const link = { room: made.room(), fragment: made.fragment() };
		const service = fakeService({ closed: true, relay: true });
		const ann = tab(
			service,
			link,
			undefined,
			{ seed: organizer.seed, name: 'Ann' },
			service.organizer
		);
		ann.join();
		await settle();
		const guests = [];
		for (const name of ['Bob', 'Cid']) {
			const guest = tab(service, link, undefined, { name });
			guest.join();
			await settle();
			ann.host.answerKnock(true);
			await settle();
			guests.push(guest);
		}
		return { ann, bob: guests[0], cid: guests[1] };
	}

	const keyOf = (
		one: { host: { view: { roster: { name: string; key: Uint8Array }[] } } },
		name: string
	) => one.host.view.roster.find((seat) => seat.name === name)?.key as Uint8Array;
	const leafOf = (
		one: { host: { view: { roster: { name: string; leaf: number }[] } } },
		name: string
	) => one.host.view.roster.find((seat) => seat.name === name)?.leaf;

	it('lets the organizer give the word and shows everybody who speaks', async () => {
		const { ann, bob, cid } = await talkRoom();
		for (const one of [ann, bob, cid]) expect(one.host.view.talk).toBeNull();
		ann.host.giveWord([keyOf(ann, 'Bob')]);
		await settle();
		for (const one of [ann, bob, cid]) {
			expect([...(one.host.view.talk ?? [])].sort()).toEqual(
				[leafOf(one, 'Ann'), leafOf(one, 'Bob')].sort()
			);
		}
		// Withdrawing the floor from all ends talk mode.
		ann.host.giveWord(null);
		await settle();
		for (const one of [ann, bob, cid]) expect(one.host.view.talk).toBeNull();
	});

	it('turns talk mode on with nobody but the organizer speaking', async () => {
		const { ann, bob, cid } = await talkRoom();
		ann.host.giveWord([]);
		await settle();
		for (const one of [ann, bob, cid]) {
			expect(one.host.view.talk).toEqual([leafOf(one, 'Ann')]);
		}
	});

	it('does not take the word from a guest, and shows hands only in talk mode', async () => {
		const { ann, bob, cid } = await talkRoom();
		bob.host.giveWord([keyOf(bob, 'Cid')]);
		await settle();
		for (const one of [ann, bob, cid]) expect(one.host.view.talk).toBeNull();
		cid.host.raiseHand(true);
		await settle();
		for (const one of [ann, bob, cid]) expect(one.host.view.hands).toEqual([]);
		ann.host.giveWord([keyOf(ann, 'Bob')]);
		await settle();
		cid.host.raiseHand(true);
		await settle();
		for (const one of [ann, bob, cid])
			expect(one.host.view.hands).toEqual([leafOf(one, 'Cid')]);
	});
});
