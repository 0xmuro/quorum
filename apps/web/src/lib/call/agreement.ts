// SPDX-License-Identifier: AGPL-3.0-only

// What a connection may negotiate. Only what passes a frame transform is offered: DTMF bypasses it,
// and other audio formats were never tested with it.

export type Kind = 'audio' | 'video';

/** The one protected format of each kind. */
const PRIMARY: Record<Kind, string> = { audio: 'audio/opus', video: 'video/vp8' };
/** Allowed alongside: retransmission of protected frames. */
const BESIDE: Record<Kind, readonly string[]> = { audio: [], video: ['video/rtx'] };

interface Codec {
	mimeType: string;
}

const named = (codec: Codec) => codec.mimeType.toLowerCase();

function kindOf(track: { kind: string }): Kind {
	if (track.kind !== 'audio' && track.kind !== 'video') throw new Error('a track of no kind');
	return track.kind;
}

/** Codec preferences of a kind from the browser's capabilities. */
export function preferred<C extends Codec>(kind: Kind, all: readonly C[]): C[] {
	const primary = all.filter((codec) => named(codec) === PRIMARY[kind]);
	if (primary.length === 0) throw new Error(`this browser offers no ${PRIMARY[kind]}`);
	return [...primary, ...all.filter((codec) => BESIDE[kind].includes(named(codec)))];
}

export interface Transceiver {
	sender: { transform: unknown; getParameters(): { codecs: readonly Codec[] } };
	receiver: { transform: unknown; track: { kind: string } };
}

/**
 * Throws unless there is one audio and two video transceivers (camera and screen) with a
 * transform on every end; a browser passes frames unchanged without one.
 */
export function requireGuarded(transceivers: readonly Transceiver[]): void {
	const kinds = transceivers.map((t) => kindOf(t.receiver.track)).sort();
	if (kinds.join() !== 'audio,video,video') throw new Error('not one sound and two videos');
	for (const { sender, receiver } of transceivers) {
		if (!sender.transform || !receiver.transform) throw new Error('an end without a transform');
	}
}

/**
 * A relay connection: one sending line per kind and `slots` receiving, with a transform on
 * every used end.
 */
export interface RelayTransceiver {
	direction: string;
	sender: { transform: unknown; getParameters(): { codecs: readonly Codec[] } };
	receiver: {
		transform: unknown;
		track: { kind: string };
		getParameters?(): { codecs: readonly Codec[] };
	};
}

export function requireGuardedRelay(
	transceivers: readonly RelayTransceiver[],
	slots: number,
	screen = false
): void {
	const sending = transceivers.filter((t) => t.direction === 'sendonly');
	const receiving = transceivers.filter((t) => t.direction === 'recvonly');
	if (sending.length + receiving.length !== transceivers.length) {
		throw new Error('a line that neither sends nor receives');
	}
	const count = (list: readonly RelayTransceiver[], kind: Kind) =>
		list.filter((t) => kindOf(t.receiver.track) === kind).length;
	// A screen adds one video line each way.
	const more = (kind: Kind) => (screen && kind === 'video' ? 1 : 0);
	for (const kind of ['audio', 'video'] as const) {
		if (
			count(sending, kind) !== 1 + more(kind) ||
			count(receiving, kind) !== slots + more(kind)
		) {
			throw new Error(`not the lines of ${kind} a page with ${slots} slots has`);
		}
	}
	if (sending.some((t) => !t.sender.transform) || receiving.some((t) => !t.receiver.transform)) {
		throw new Error('an end without a transform');
	}
}

/** Throws unless every used line agreed on the protected format and its companions. */
export function requireAgreedRelay(transceivers: readonly RelayTransceiver[]): void {
	for (const transceiver of transceivers) {
		const kind = kindOf(transceiver.receiver.track);
		const parameters =
			transceiver.direction === 'sendonly'
				? transceiver.sender.getParameters()
				: transceiver.receiver.getParameters?.();
		// A browser that does not report a receiving line's agreement has it checked on the sending one.
		if (!parameters) continue;
		const agreed = parameters.codecs.map(named);
		const foreign = agreed.some(
			(type) => type !== PRIMARY[kind] && !BESIDE[kind].includes(type)
		);
		if (
			foreign ||
			((transceiver.direction === 'sendonly' || agreed.length > 0) &&
				!agreed.includes(PRIMARY[kind]))
		) {
			throw new Error(`another format than ${PRIMARY[kind]} was agreed`);
		}
	}
}

/** Throws unless the agreed sending format is the protected one and its companions. */
export function requireAgreed(transceivers: readonly Transceiver[]): void {
	for (const { sender, receiver } of transceivers) {
		const kind = kindOf(receiver.track);
		const agreed = sender.getParameters().codecs.map(named);
		const foreign = agreed.some(
			(type) => type !== PRIMARY[kind] && !BESIDE[kind].includes(type)
		);
		if (foreign || !agreed.includes(PRIMARY[kind])) {
			throw new Error(`another format than ${PRIMARY[kind]} was agreed`);
		}
	}
}
