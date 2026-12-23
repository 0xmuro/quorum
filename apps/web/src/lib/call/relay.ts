// SPDX-License-Identifier: AGPL-3.0-only

// The browser connection to the relay. Every frame passes through the room worker, as in a call of
// two. It has one sending audio and video line and a receiving slot per other member. Nothing
// is renegotiated on join or leave: the relay puts each sender in a free slot and the worker names
// the sender of each frame it opens.
//
// Video is sent in three simulcast layers. On a data channel the page says how much of each slot it
// wants and hears what each carries and which own layers are wanted (view.ts); unwanted layers are
// not encoded.
//
// A screen or document uses two more lines: one sending, after the camera, and one receiving the
// screen of the sender the page names, after the slots. The relay has no rule on who presents.
//
// A ticket admits the connection. It is requested after the offer, as it names this
// connection's certificate, travels in a header, never in a URL, and is not stored.

import type { FromWorker, Kind, TransformOptions } from '#lib/room/messages.ts';
import { preferred, requireAgreedRelay, requireGuardedRelay } from './agreement.ts';
import { Guarding } from './guarding.ts';
import { renewing } from './renewal.ts';
import type { RelayHooks, RelayPeer } from './host.ts';
import { Slots, type Tile } from './slots.ts';
import { keyFramesEncoded } from './encoded.ts';
import { addScreenLine, asScreen, SCREEN_SLOT, type Shown } from './share.ts';
import { activeLayers, LAYERS, readTold, VIEW_LABEL, type Wants, wantsMessage } from './view.ts';

/** Other members a connection can show: group size minus one. */
export const SLOTS = 7;
/** ICE gathering time before the offer is sent with what there is. */
const GATHER_MS = 3_000;
/** Relay answer timeout. */
const JOIN_MS = 10_000;

export interface RelaySetup {
	/** The sent audio and video. */
	stream: MediaStream;
	/** Room worker of the current stay. */
	worker(): Worker;
	/**
	 * Relay base behind this site's proxy: `<endpoint>/<relay>/join`, with the relay named by the
	 * ticket.
	 */
	endpoint: string;
	/** Called when who may be played changes. */
	tiles(tiles: Tile<MediaStreamTrack>[]): void;
	/** Wanted size per sender, page visibility and whose screen. */
	wants: Wants;
	/** Called when the screen line's content changes. */
	shown(screen: Shown<MediaStreamTrack> | null): void;
}

/**
 * Certificate of an offer: the SHA-256 on every `a=fingerprint:` line, all equal;
 * otherwise `null`. The relay requires the ticket's certificate on every such line.
 */
export function fingerprintOf(sdp: string): Uint8Array | null {
	let found: string | null = null;
	for (const line of sdp.split('\n')) {
		const match = /^a=fingerprint:(\S+) (\S+)\s*$/.exec(line);
		if (!match) continue;
		if (match[1].toLowerCase() !== 'sha-256') return null;
		const hex = match[2].toUpperCase();
		if (found !== null && found !== hex) return null;
		found = hex;
	}
	if (found === null || !/^(?:[0-9A-F]{2}:){31}[0-9A-F]{2}$/.test(found)) return null;
	return Uint8Array.from(found.split(':'), (pair) => Number.parseInt(pair, 16));
}

export function relayPeer(
	setup: RelaySetup,
	id: number,
	hooks: RelayHooks,
	request: typeof fetch = (input, init) => fetch(input, init)
): RelayPeer {
	const worker = setup.worker();
	const connection = new RTCPeerConnection({ iceServers: [], bundlePolicy: 'max-bundle' });
	const listening = new AbortController();
	const slots = new Slots<MediaStreamTrack>();
	const sending = new Map<Kind, RTCRtpSender>();
	let closed = false;
	let stopRenewing: () => void = () => undefined;
	let ends = 0;
	let channel: RTCDataChannel | null = null;
	// Screen line state: content, sender of its frames and whether paused.
	let screenSender: RTCRtpSender | null = null;
	let screenReceiver: RTCRtpReceiver | null = null;
	let screenTrack: MediaStreamTrack | null = null;
	let screenFrom: number | null = null;
	let screenPaused = false;
	const showScreen = () => {
		if (closed) return;
		setup.shown(
			screenTrack && screenFrom !== null
				? { track: screenTrack, sender: screenFrom, paused: screenPaused }
				: null
		);
	};

	const protect = (
		end: RTCRtpSender | RTCRtpReceiver,
		side: TransformOptions['side'],
		kind: Kind,
		slot?: number,
		screen?: true
	) => {
		const options: TransformOptions = {
			connection: id,
			side,
			kind,
			...(slot === undefined ? {} : { slot }),
			...(screen ? { screen } : {})
		};
		end.transform = new RTCRtpScriptTransform(worker, options);
		ends += 1;
	};

	try {
		for (const track of setup.stream.getTracks()) {
			const kind = track.kind as Kind;
			const transceiver = connection.addTransceiver(track, {
				direction: 'sendonly',
				streams: [setup.stream],
				...(kind === 'video'
					? { sendEncodings: LAYERS.map((layer) => ({ ...layer })) }
					: {})
			});
			protect(transceiver.sender, 'send', kind);
			sending.set(kind, transceiver.sender);
		}
		// The own screen line, after the camera; empty until presenting.
		const screenOut = addScreenLine(connection);
		protect(screenOut.sender, 'send', 'video', undefined, true);
		screenSender = screenOut.sender;
		const receivers = new Map<RTCRtpReceiver, { slot: number; kind: Kind }>();
		for (let slot = 0; slot < SLOTS; slot += 1) {
			for (const kind of ['audio', 'video'] as const) {
				const transceiver = connection.addTransceiver(kind, { direction: 'recvonly' });
				protect(transceiver.receiver, 'receive', kind, slot);
				receivers.set(transceiver.receiver, { slot, kind });
			}
		}
		// The presenter's screen line, after the slots.
		const screenIn = connection.addTransceiver('video', { direction: 'recvonly' });
		protect(screenIn.receiver, 'receive', 'video', SCREEN_SLOT, true);
		screenReceiver = screenIn.receiver;
		for (const transceiver of connection.getTransceivers()) {
			const kind = transceiver.receiver.track.kind as Kind;
			transceiver.setCodecPreferences(
				preferred(kind, RTCRtpReceiver.getCapabilities(kind)?.codecs ?? [])
			);
		}
		channel = connection.createDataChannel(VIEW_LABEL, { ordered: true });
		channel.binaryType = 'arraybuffer';
		connection.ontrack = ({ receiver, track }) => {
			if (receiver === screenReceiver) {
				screenTrack = track;
				showScreen();
				return;
			}
			const line = receivers.get(receiver);
			if (!line) return;
			slots.arrived(line.slot, line.kind, track);
			if (!closed) setup.tiles(slots.tiles());
		};
	} catch (error) {
		listening.abort();
		connection.close();
		throw error;
	}

	// All own ends exist now, so the worker can speak for them.
	const guarding = new Guarding(ends);
	const failed = () => {
		guarding.abandon();
		if (!closed) hooks.failed();
	};
	const heard = (handle: (message: FromWorker) => void) =>
		worker.addEventListener('message', ({ data }: MessageEvent<FromWorker>) => handle(data), {
			signal: listening.signal
		});
	// Wants are resent when they or a slot's sender change.
	let said = '';
	const sayWants = () => {
		if (closed || channel?.readyState !== 'open') return;
		const caps = Array.from({ length: SLOTS }, (_, slot) =>
			setup.wants.of(slots.senderIn(slot))
		);
		// The relay knows senders by slot, not leaf.
		const presenter = setup.wants.screen;
		const from =
			presenter === null
				? -1
				: (Array.from({ length: SLOTS }, (_, slot) => slot).find(
						(slot) => slots.senderIn(slot) === presenter
					) ?? -1);
		const saying = `${caps.join()}/${from}`;
		if (saying === said) return;
		said = saying;
		channel.send(wantsMessage(caps, from < 0 ? null : from));
	};
	const unlisten = setup.wants.listen(sayWants);
	listening.signal.addEventListener('abort', unlisten);
	channel?.addEventListener('open', sayWants, { signal: listening.signal });
	// Unwanted own layers are not encoded; one change at a time, as browsers require.
	let layering = Promise.resolve();
	const ownLayers = (wanted: number) => {
		layering = layering.then(async () => {
			const video = sending.get('video');
			if (!video || closed) return;
			const on = activeLayers(wanted);
			const parameters = video.getParameters();
			let changed = false;
			for (const encoding of parameters.encodings) {
				const want = on[LAYERS.findIndex((layer) => layer.rid === encoding.rid)] ?? true;
				if (encoding.active !== want) {
					encoding.active = want;
					changed = true;
				}
			}
			if (changed) await video.setParameters(parameters).catch(() => undefined);
		});
	};
	channel?.addEventListener(
		'message',
		({ data }: MessageEvent<unknown>) => {
			if (!(data instanceof ArrayBuffer)) return;
			const told = readTold(data);
			if (!told) return;
			told.carried.forEach((carried, slot) => slots.paused(slot, carried === 'paused'));
			if (!closed) setup.tiles(slots.tiles());
			ownLayers(told.wanted);
			if (screenPaused !== (told.screen === 'paused')) {
				screenPaused = told.screen === 'paused';
				showScreen();
			}
		},
		{ signal: listening.signal }
	);
	heard((message) => {
		if (message.type === 'guarding' && message.connection === id) guarding.heard();
		if (message.type === 'broken') failed();
		if (message.type === 'sender' && message.connection === id && message.screen) {
			screenFrom = message.sender;
			showScreen();
			return;
		}
		if (message.type === 'sender' && message.connection === id) {
			slots.opened(message.slot, message.kind, message.sender);
			if (!closed) setup.tiles(slots.tiles());
			sayWants();
		}
	});
	worker.addEventListener('error', failed, { signal: listening.signal });

	connection.onconnectionstatechange = () => {
		if (closed) return;
		if (connection.connectionState === 'connected') hooks.connected();
		if (connection.connectionState === 'disconnected') hooks.interrupted();
		if (connection.connectionState === 'failed') hooks.failed();
	};

	const gathered = () =>
		new Promise<void>((resolve) => {
			if (connection.iceGatheringState === 'complete') return resolve();
			const done = () => {
				if (connection.iceGatheringState !== 'complete') return;
				connection.removeEventListener('icegatheringstatechange', done);
				resolve();
			};
			connection.addEventListener('icegatheringstatechange', done);
			setTimeout(resolve, GATHER_MS);
		});

	const join = async () => {
		await guarding.ready();
		requireGuardedRelay(connection.getTransceivers(), SLOTS, true);
		await connection.setLocalDescription(await connection.createOffer());
		await gathered();
		const offer = connection.localDescription?.sdp;
		if (!offer) throw new Error('the browser made no description');
		const fingerprint = fingerprintOf(offer);
		if (!fingerprint) throw new Error('the offer shows no single certificate');
		const pass = await hooks.ticket(fingerprint);
		if (closed) return;
		if (!pass) throw new Error('no ticket');
		const reply = await request(`${setup.endpoint}/${pass.relay}/join`, {
			method: 'POST',
			headers: {
				authorization: `Quorum-Ticket ${pass.ticket}`,
				'content-type': 'application/sdp'
			},
			body: offer,
			cache: 'no-store',
			credentials: 'omit',
			redirect: 'error',
			signal: AbortSignal.timeout(JOIN_MS)
		});
		if (reply.status !== 200) throw new Error('the relay did not let us in');
		const answer = await reply.text();
		if (closed) return;
		await connection.setRemoteDescription({ type: 'answer', sdp: answer });
		requireAgreedRelay(connection.getTransceivers());
		if (closed) return;
		// Renews the ticket before it expires to keep the stay.
		stopRenewing = renewing(pass.ticket, {
			ticket: async () =>
				closed ? null : ((await hooks.ticket(fingerprint))?.ticket ?? null),
			send(message) {
				if (closed || channel?.readyState !== 'open') return false;
				channel.send(message);
				return true;
			}
		});
	};
	join().catch(() => {
		if (!closed) hooks.failed();
	});

	const replaceOn = async (kind: Kind, track: MediaStreamTrack) => {
		await sending.get(kind)?.replaceTrack(track);
	};
	return {
		picture: (track) => replaceOn('video', track),
		sound: (track) => replaceOn('audio', track),
		keyFrames: () => keyFramesEncoded(sending.get('video')),
		async screen(track) {
			await screenSender?.replaceTrack(track ? asScreen(track) : null);
		},
		close() {
			closed = true;
			stopRenewing();
			guarding.abandon();
			listening.abort();
			connection.close();
		}
	};
}
