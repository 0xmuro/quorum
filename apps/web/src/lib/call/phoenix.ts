// SPDX-License-Identifier: AGPL-3.0-only

// Control connection: the room's Phoenix channel, plus HTTP for Welcomes.

import { Socket } from 'phoenix';
import type { ServiceAnswer } from '#lib/room/messages.ts';
import type { Control, ControlSession } from './host.ts';
import {
	readCommit,
	readIce,
	readJoinReply,
	readMember,
	readMembers,
	readOpened,
	readReason,
	readRefusal,
	readSignal,
	readTicket,
	toBase64,
	type PresentAnswer,
	type RelayTicket,
	readPresenter,
	readPresentRefusal
} from './messages.ts';

const WELCOME_TIMEOUT_MS = 15_000;
/** Socket heartbeat (spec/limits.txt, `socket_heartbeat_ms`). */
export const HEARTBEAT_MS = 10_000;
/** Wait for ICE servers before connecting without. */
const ICE_TIMEOUT_MS = 5_000;
/** Wait for a relay ticket. */
const TICKET_TIMEOUT_MS = 5_000;
/** Maximum stored Welcome (spec/limits.txt, `max_welcome_bytes`). */
const MAX_WELCOME_BYTES = 67_108_864;

function hex(bytes: Uint8Array): string {
	return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** Welcomes over HTTP. `pass` travels in a header, never the URL. */
export function welcomes(
	room: string,
	pass: string,
	request: typeof fetch = (input, init) => fetch(input, init)
): Pick<ControlSession, 'leaveWelcome' | 'fetchWelcome'> {
	const address = (id: Uint8Array) => `/rooms/${room}/welcomes/${hex(id)}`;
	const authorization = `Quorum ${pass}`;
	const options = () => ({
		cache: 'no-store' as const,
		credentials: 'omit' as const,
		redirect: 'error' as const,
		signal: AbortSignal.timeout(WELCOME_TIMEOUT_MS)
	});
	return {
		async leaveWelcome(id, welcome, signature) {
			try {
				const reply = await request(address(id), {
					...options(),
					method: 'PUT',
					headers: {
						authorization,
						'content-type': 'application/octet-stream',
						'quorum-signature': toBase64(signature)
					},
					body: welcome.slice()
				});
				return reply.status === 201;
			} catch {
				return false;
			}
		},
		async fetchWelcome(id) {
			try {
				const reply = await request(address(id), {
					...options(),
					headers: { authorization }
				});
				if (reply.status !== 200) return null;
				const body = await reply.arrayBuffer();
				return body.byteLength <= MAX_WELCOME_BYTES ? new Uint8Array(body) : null;
			} catch {
				return null;
			}
		}
	};
}

/**
 * Control channel. `pass` travels in the WebSocket protocol header, not the URL. `host` proves
 * the organizer of a closed room; `founder` may open a new room.
 */
export function phoenixControl(
	pass: string,
	host: Uint8Array | null = null,
	founder: string | null = null,
	endpoint = '/socket'
): Control {
	return {
		open(room, events) {
			const socket = new Socket(endpoint, {
				authToken: pass,
				heartbeatIntervalMs: HEARTBEAT_MS
			});
			socket.connect();
			const channel = socket.channel(`room:${room}`, {
				...(host && { host: toBase64(host) }),
				...(founder && { founder })
			});
			let inside = false;
			const lost = () => {
				inside = false;
				events.failed();
			};

			channel.on('signal', (payload: unknown) => {
				const signal = readSignal(payload);
				if (signal) events.passed(signal.from, signal.data);
			});
			channel.on('commit', (payload: unknown) => {
				const commit = readCommit(payload);
				if (commit) events.commit(commit.epoch, commit.commit);
			});
			// All changes of one room step arrive as one list.
			channel.on('peers_joined', (payload: unknown) => {
				for (const member of readMembers(payload) ?? []) events.peerJoined(member);
			});
			channel.on('peers_left', (payload: unknown) => {
				for (const member of readMembers(payload) ?? []) events.peerLeft(member);
			});
			channel.on('knock', (payload: unknown) => {
				const member = readMember(payload);
				if (member !== null) events.knock(member);
			});
			channel.on('presenter', (payload: unknown) => {
				const member = readPresenter(payload);
				if (member !== undefined) events.presenter(member);
			});
			channel.on('held', () => events.held());
			channel.on('replaced', () => events.replaced());
			channel.on('excluded', () => events.excluded());
			channel.on('queue', (payload: unknown) => {
				const others = readOpened(payload);
				if (others) events.opened(others);
			});
			channel.onError(lost);
			// These replies recur on every rejoin after a lost connection.
			channel
				.join()
				.receive('ok', (reply: unknown) => {
					const entry = readJoinReply(reply);
					if (entry === null) return lost();
					inside = true;
					events.joined(entry.member, entry.others, entry.gated, entry.relay);
				})
				.receive('error', (reply: unknown) => events.refused(readReason(reply)))
				.receive('timeout', lost);

			// Delivery messages are never buffered, since epochs move on.
			const move = (event: 'claim' | 'commit' | 'gate' | 'put_out', payload: object) =>
				new Promise<ServiceAnswer>((resolve) => {
					if (!inside) return resolve('refused');
					channel
						.push(event, payload)
						.receive('ok', () => resolve('accepted'))
						.receive('error', (reply: unknown) => resolve(readRefusal(reply)))
						.receive('timeout', () => resolve('refused'));
				});

			return {
				pass(to, data) {
					if (inside) channel.push('signal', { to, data: toBase64(data) });
				},
				claim: (epoch, key, signature) =>
					move('claim', { epoch, key: toBase64(key), signature: toBase64(signature) }),
				putOut(epoch, member, signature) {
					void move('put_out', { epoch, member, signature: toBase64(signature) });
				},
				gate(epoch, signature) {
					void move('gate', { epoch, signature: toBase64(signature) });
				},
				commit: (fromEpoch, commit, nextKey, signature) =>
					move('commit', {
						from_epoch: fromEpoch,
						payload: toBase64(commit),
						next_key: toBase64(nextKey),
						signature: toBase64(signature)
					}),
				present: (on) =>
					new Promise<PresentAnswer>((resolve) => {
						if (!inside) return resolve('not_inside');
						channel
							.push('present', { on })
							.receive('ok', () => resolve('ok'))
							.receive('error', (reply: unknown) =>
								resolve(readPresentRefusal(reply))
							)
							.receive('timeout', () => resolve('failed'));
					}),
				relayTicket: (epoch, fingerprint, signature) =>
					new Promise<RelayTicket | null>((resolve) => {
						if (!inside) return resolve(null);
						channel
							.push(
								'relay_ticket',
								{
									epoch,
									fingerprint: toBase64(fingerprint),
									signature: toBase64(signature)
								},
								TICKET_TIMEOUT_MS
							)
							.receive('ok', (reply: unknown) => resolve(readTicket(reply)))
							.receive('error', () => resolve(null))
							.receive('timeout', () => resolve(null));
					}),
				...welcomes(room, pass),
				ice: () =>
					new Promise<RTCIceServer[]>((resolve) => {
						if (!inside) return resolve([]);
						channel
							.push('ice', {}, ICE_TIMEOUT_MS)
							.receive('ok', (reply: unknown) => resolve(readIce(reply)))
							.receive('error', () => resolve([]))
							.receive('timeout', () => resolve([]));
					}),
				close() {
					inside = false;
					channel.leave();
					socket.disconnect();
				}
			};
		}
	};
}
