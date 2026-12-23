// SPDX-License-Identifier: AGPL-3.0-only

// Messages of the room channel (control/lib/quorum_control_web/channels/room_channel.ex). Incoming
// data is from the server and other members: shape and size are checked here, meaning is decided by
// the core.

import type { ServiceAnswer } from '#lib/room/messages.ts';

/** Maximum signal between members (spec/limits.txt, `max_signal_bytes`). */
export const MAX_SIGNAL_BYTES = 69_632;
/** Maximum commit (spec/limits.txt, `max_commit_bytes`). */
export const MAX_COMMIT_BYTES = 8_388_608;

const U32 = 0xffff_ffff;

function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === 'object' && value !== null;
}

function isCount(value: unknown, max: number): value is number {
	return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= max;
}

function isMember(value: unknown): value is number {
	return isCount(value, U32) && value > 0;
}

export function toBase64(bytes: Uint8Array): string {
	let text = '';
	// In chunks, as argument lists are limited.
	for (let at = 0; at < bytes.length; at += 0x8000) {
		text += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
	}
	return btoa(text);
}

const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

/** Decodes padded base64 of 1 to `max` bytes. */
export function fromBase64(value: unknown, max: number): Uint8Array | null {
	if (typeof value !== 'string' || value === '' || value.length > Math.ceil(max / 3) * 4) {
		return null;
	}
	if (!BASE64.test(value)) return null;
	const bytes = Uint8Array.from(atob(value), (c) => c.charCodeAt(0));
	return bytes.length <= max ? bytes : null;
}

/** Own number and present members from a join reply. */
export function readJoinReply(
	reply: unknown
): { member: number; others: number[]; gated: boolean; relay: boolean } | null {
	if (!isRecord(reply) || !isMember(reply.member) || !Array.isArray(reply.others)) return null;
	const others: unknown[] = reply.others;
	if (!others.every(isMember)) return null;
	return {
		member: reply.member,
		others,
		gated: reply.gated === true,
		relay: reply.relay === true
	};
}

const TICKET = /^[A-Za-z0-9_-]{214}$/;
const RELAY = /^[0-9a-f]{32}$/;

/** A ticket and its relay, the room's relay. */
export interface RelayTicket {
	ticket: string;
	/** Relay id, 32 hex digits, in `/relay/<relay>/join`. */
	relay: string;
}

/** Parses a relay ticket, or `null`. */
export function readTicket(reply: unknown): RelayTicket | null {
	return isRecord(reply) &&
		typeof reply.ticket === 'string' &&
		TICKET.test(reply.ticket) &&
		typeof reply.relay === 'string' &&
		RELAY.test(reply.relay)
		? { ticket: reply.ticket, relay: reply.relay }
		: null;
}

/** Members present, told to a waiting member; `null` if malformed. */
export function readOpened(payload: unknown): number[] | null {
	if (!isRecord(payload) || payload.position !== 0 || !Array.isArray(payload.others)) return null;
	const others: unknown[] = payload.others;
	return others.every(isMember) ? others : null;
}

/** Refusal reason, or the empty string. */
export function readReason(reply: unknown): string {
	return isRecord(reply) && typeof reply.reason === 'string' ? reply.reason : '';
}

export function readMember(payload: unknown): number | null {
	return isRecord(payload) && isMember(payload.member) ? payload.member : null;
}

/** Maximum members in one message, above any room size. */
const MEMBERS_MAX = 100_000;

/** Members who joined or left in one room step, or `null`. */
export function readMembers(payload: unknown): number[] | null {
	if (!isRecord(payload) || !Array.isArray(payload.members)) return null;
	const members: unknown[] = payload.members;
	return members.length <= MEMBERS_MAX && members.every(isMember) ? members : null;
}

/** The presenter per the server: a member, `null` for nobody, `undefined` if malformed. */
export function readPresenter(payload: unknown): number | null | undefined {
	if (!isRecord(payload)) return undefined;
	if (payload.member === null) return null;
	return isMember(payload.member) ? payload.member : undefined;
}

/** Server answer to a request to present. */
export type PresentAnswer = 'ok' | 'busy' | 'not_organizer' | 'not_inside' | 'failed';

export function readPresentRefusal(reply: unknown): PresentAnswer {
	const reason = readReason(reply);
	return reason === 'busy' || reason === 'not_organizer' || reason === 'not_inside'
		? reason
		: 'failed';
}

/** A message from another member. */
export function readSignal(payload: unknown): { from: number; data: Uint8Array } | null {
	if (!isRecord(payload) || !isMember(payload.from)) return null;
	const data = fromBase64(payload.data, MAX_SIGNAL_BYTES);
	return data ? { from: payload.from, data } : null;
}

/** A commit from the delivery service and the epoch it led to. */
export function readCommit(payload: unknown): { epoch: number; commit: Uint8Array } | null {
	if (!isRecord(payload) || !isCount(payload.epoch, Number.MAX_SAFE_INTEGER)) return null;
	const commit = fromBase64(payload.payload, MAX_COMMIT_BYTES);
	return commit ? { epoch: payload.epoch, commit } : null;
}

const ICE_URL = /^(?:stun|turns?):[^\s]{1,256}$/;
const MAX_ICE_SERVERS = 4;
const MAX_ICE_URLS = 8;
const MAX_ICE_FIELD = 256;

const isField = (value: unknown): value is string =>
	typeof value === 'string' && value.length <= MAX_ICE_FIELD;

/**
 * ICE servers for a new connection. Unfit entries are dropped, so the browser never gets
 * something else.
 */
export function readIce(reply: unknown): RTCIceServer[] {
	if (!isRecord(reply) || !Array.isArray(reply.servers)) return [];
	const given: unknown[] = reply.servers.slice(0, MAX_ICE_SERVERS);
	return given.flatMap((server) => {
		if (!isRecord(server) || !Array.isArray(server.urls)) return [];
		const named: unknown[] = server.urls.slice(0, MAX_ICE_URLS);
		const urls = named.filter(
			(url): url is string => typeof url === 'string' && ICE_URL.test(url)
		);
		if (urls.length === 0) return [];
		const { username, credential } = server;
		if (isField(username) && isField(credential)) return [{ urls, username, credential }];
		// A browser rejects a TURN entry without password and with it the whole list.
		const open = urls.filter((url) => url.startsWith('stun:'));
		return open.length > 0 ? [{ urls: open }] : [];
	});
}

/** Meaning of a delivery service refusal of a claim or commit. */
export function readRefusal(reply: unknown): Exclude<ServiceAnswer, 'accepted'> {
	const reason = readReason(reply);
	if (reason === 'claimed' || reason === 'stale_epoch') return 'behind';
	return reason === 'unclaimed' ? 'unclaimed' : 'refused';
}
