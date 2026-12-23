// SPDX-License-Identifier: AGPL-3.0-only

// Room worker of one stay: the MLS group, signing key and media keys live only here and in its
// WebAssembly memory, and every encoded frame of every connection passes through.

import { loadRoom } from '#lib/core/room.ts';
import { Media, RoomMember } from '#lib/core/room-pkg/quorum_room.js';
import { transformFrame, type EncodedFrame } from '#lib/media/transform.ts';
import { RoomDriver } from './driver.ts';
import { KeyWait } from './keywait.ts';
import type { FromWorker, ToWorker, TransformOptions } from './messages.ts';

/** AES-128-GCM of RFC 9605, the room default. */
const SUITE = 0x0004;
const REPORT_EVERY_MS = 500;
/** How long a frame without its key waits for the next epoch (`KeyWait`). */
const WAIT_FOR_KEYS_MS = 1_000;

interface Transformer {
	readable: ReadableStream<EncodedFrame>;
	writable: WritableStream<EncodedFrame>;
	options: TransformOptions;
	sendKeyFrameRequest?: () => Promise<unknown>;
}

// Worker globals used here; the type library is the page's.
interface Scope {
	onmessage: ((event: MessageEvent<ToWorker>) => void) | null;
	onrtctransform: ((event: { transformer: Transformer }) => void) | null;
	postMessage(message: FromWorker): void;
}

const scope = globalThis as unknown as Scope;
const counts = { sealed: 0, opened: 0, dropped: 0, waited: 0 };

// Frames ahead of their key wait for the next epoch.
const keyWait = new KeyWait(WAIT_FOR_KEYS_MS);

const clock = {
	now: () => performance.now(),
	after(ms: number, run: () => void) {
		const timer = setTimeout(() => guard(run), ms);
		return () => clearTimeout(timer);
	}
};

/** Runs a room step; after a failure nothing can be relied on. */
function guard(step: () => void): void {
	try {
		step();
	} catch {
		scope.postMessage({ type: 'broken' });
	}
}

let begin: (start: Extract<ToWorker, { type: 'start' }>) => void;
const begun = new Promise<Extract<ToWorker, { type: 'start' }>>((resolve) => (begin = resolve));

const ready = begun.then(async (start) => {
	const memory = await loadRoom();
	const member = new RoomMember(start.fragment, SUITE, start.seed, start.name);
	if (start.rekeyAfterMs !== undefined) member.rekeyAfter(start.rekeyAfterMs);
	const driver = new RoomDriver(member, clock, (event) => {
		if (event.type === 'epoch') keyWait.changed();
		scope.postMessage({ type: 'room', event });
	});
	return { memory, member, driver };
});
ready.catch(() => scope.postMessage({ type: 'broken' }));

scope.onmessage = ({ data }) => {
	if (data.type === 'start') return begin(data);
	// Callbacks on one promise run in registration order.
	void ready.then(
		({ driver }) => guard(() => driver.handle(data.input)),
		() => undefined
	);
};

scope.onrtctransform = ({ transformer }) => {
	const { connection, side, kind, slot, screen } = transformer.options;
	const line = screen ? { screen } : {};
	const media = kind === 'audio' ? Media.Opus : Media.Vp8;
	let proved = false;
	/** Relayed call: sender named by the last frame of this end. */
	let sender: number | null = null;
	// A frame missed its key, so the video needs a restart.
	let missed = false;
	const waiting = keyWait.end();
	const protect = new TransformStream<EncodedFrame, EncodedFrame>({
		async transform(frame, controller) {
			const { member, memory } = await ready;
			const attempt = () =>
				transformFrame(member, memory, side, media, frame, performance.now());
			// A frame whose key may be coming waits, and later frames queue behind it.
			const result =
				side === 'receive'
					? await keyWait.open(waiting, attempt, () => member.lackedKey())
					: attempt()
						? 'opened'
						: 'dropped';
			if (result === 'waited') counts.waited += 1;
			if (result === 'dropped') {
				counts.dropped += 1;
				missed ||= side === 'receive' && member.lackedKey();
				return;
			}
			counts[side === 'send' ? 'sealed' : 'opened'] += 1;
			controller.enqueue(frame);
			if (side === 'receive' && !proved) {
				proved = true;
				scope.postMessage({ type: 'playable', connection, kind, ...line });
			}
			if (side === 'receive' && slot !== undefined) {
				const named = member.lastSender();
				if (named !== sender) {
					sender = named;
					scope.postMessage({
						type: 'sender',
						connection,
						kind,
						slot,
						sender: named,
						...line
					});
				}
			}
			if (missed && kind === 'video') {
				missed = false;
				transformer.sendKeyFrameRequest?.().catch(() => undefined);
			}
		}
	});
	// A closed connection ends the streams with an error nobody needs.
	transformer.readable
		.pipeThrough(protect)
		.pipeTo(transformer.writable)
		.catch(() => undefined);
	// Reported only once frames of this end arrive and can be handled; the connection describes
	// nothing before hearing this for every end (lib/call/rtc.ts).
	ready.then(
		() => scope.postMessage({ type: 'guarding', connection }),
		() => scope.postMessage({ type: 'broken' })
	);
};

setInterval(() => scope.postMessage({ type: 'frames', ...counts }), REPORT_EVERY_MS);
