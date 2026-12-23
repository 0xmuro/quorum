// SPDX-License-Identifier: AGPL-3.0-only

// Browser connections whose every frame passes the room worker. A browser without
// RTCRtpScriptTransform cannot take part. Nothing is negotiated outside the transform or before the
// worker guards every end (guarding.ts), and nothing of the other member plays before the worker
// shows that its frames come through it (playback.ts).

import type { FromWorker, Kind, TransformOptions } from '#lib/room/messages.ts';
import { preferred, requireAgreed, requireGuarded } from './agreement.ts';
import { Guarding } from './guarding.ts';
import type { Peer, PeerHooks, Peers } from './host.ts';
import { Playback } from './playback.ts';
import { relayPeer } from './relay.ts';
import type { Wants } from './view.ts';
import { usable } from './relaying.ts';
import { keyFramesEncoded } from './encoded.ts';
import { asScreen, idleScreen, SCREEN_ENCODING, type Shown } from './share.ts';
import type { Tile } from './slots.ts';

export function supportsFrameTransforms(): boolean {
	return typeof RTCRtpScriptTransform === 'function';
}

export interface PeerSetup {
	stream: MediaStream;
	/** Room worker of the current stay. */
	worker(): Worker;
	/** What of the other member may play now; `null` for nothing. */
	remote(stream: MediaStream | null): void;
	/** The other member's screen once a frame opened; `null` otherwise. */
	shown(screen: Shown<MediaStreamTrack> | null): void;
	/** Relay only, so the other member learns no address of this one. */
	relayOnly: boolean;
	/** Where a relayed call is joined and who may be played. */
	group?: {
		endpoint: string;
		tiles(tiles: Tile<MediaStreamTrack>[]): void;
		/** Wanted size per sender. */
		wants: Wants;
	};
}

export function browserPeers(setup: PeerSetup): Peers {
	// Tags worker messages by connection.
	let connections = 0;
	const group = setup.group;
	return {
		// The single relay connection, where calls are relayed.
		relay: group
			? (hooks) => {
					connections += 1;
					return relayPeer(
						{
							stream: setup.stream,
							worker: () => setup.worker(),
							endpoint: group.endpoint,
							tiles: (tiles) => group.tiles(tiles),
							wants: group.wants,
							shown: (screen) => setup.shown(screen)
						},
						connections,
						hooks
					);
				}
			: undefined,
		// The engine decides who offers, by calling offer().
		open(_offerer, hooks, servers) {
			const worker = setup.worker();
			// The policy is set at creation and again with the servers: a configuration without it means any
			// path.
			const iceTransportPolicy: RTCIceTransportPolicy = setup.relayOnly ? 'relay' : 'all';
			const connection = new RTCPeerConnection({ iceServers: [], iceTransportPolicy });
			const listening = new AbortController();
			try {
				connections += 1;
				const configured = servers.then((iceServers) => {
					if (connection.signalingState === 'closed') return;
					connection.setConfiguration({ iceServers, iceTransportPolicy });
				});
				// A connection closed before describing anything waits for nothing.
				configured.catch(() => undefined);
				return connect(
					setup,
					worker,
					connections,
					connection,
					listening,
					hooks,
					configured
				);
			} catch (error) {
				// Nothing is negotiated yet, and a partly guarded connection never is.
				listening.abort();
				connection.close();
				throw error;
			}
		}
	};
}

/**
 * One connection through the room worker. A transform is set when its end is created and
 * never removed or replaced: Chrome passes frames around a late one, and by the standard an
 * end without one passes them unchanged. Nothing is described before the worker guards every
 * end: Safari passes frames while the worker loads. The worker outlives every connection of
 * the stay.
 */
function connect(
	setup: PeerSetup,
	worker: Worker,
	id: number,
	connection: RTCPeerConnection,
	listening: AbortController,
	hooks: PeerHooks,
	configured: Promise<void>
): Peer {
	let ends = 0;
	const protect = (
		end: RTCRtpSender | RTCRtpReceiver,
		side: TransformOptions['side'],
		kind: string,
		screen?: true
	) => {
		const options: TransformOptions = {
			connection: id,
			side,
			kind: kind as Kind,
			...(screen ? { screen } : {})
		};
		end.transform = new RTCRtpScriptTransform(worker, options);
		ends += 1;
	};

	const playback = new Playback<MediaStreamTrack>();
	let closed = false;
	const show = () => {
		const tracks = playback.playable;
		if (!closed) setup.remote(tracks.length > 0 ? new MediaStream(tracks) : null);
	};
	const heard = (handle: (message: FromWorker) => void) =>
		worker.addEventListener('message', ({ data }: MessageEvent<FromWorker>) => handle(data), {
			signal: listening.signal
		});
	// The other member's screen, played once a frame opened.
	let remoteScreen: MediaStreamTrack | null = null;
	let screenOpened = false;
	const showScreen = () => {
		if (closed) return;
		setup.shown(
			remoteScreen && screenOpened
				? { track: remoteScreen, sender: null, paused: false }
				: null
		);
	};
	heard((message) => {
		if (message.type !== 'playable' || message.connection !== id) return;
		if (message.screen) {
			screenOpened = true;
			showScreen();
			return;
		}
		playback.opened(message.kind);
		show();
	});
	const guarded = new WeakSet<RTCRtpReceiver>();
	let screenReceiver: RTCRtpReceiver | null = null;
	const guard = (receiver: RTCRtpReceiver) => {
		if (guarded.has(receiver)) return;
		guarded.add(receiver);
		protect(
			receiver,
			'receive',
			receiver.track.kind,
			receiver === screenReceiver ? true : undefined
		);
	};

	for (const track of setup.stream.getTracks()) {
		protect(connection.addTrack(track, setup.stream), 'send', track.kind);
	}
	// The screen line, after the camera, with an idle track until presenting. The other member adds
	// its own the same way and they pair by order: an end the browser creates from a description has
	// no transform.
	const idle = idleScreen();
	const screenSender = connection.addTrack(idle, new MediaStream([idle]));
	protect(screenSender, 'send', 'video', true);
	screenReceiver =
		connection.getTransceivers().find((t) => t.sender === screenSender)?.receiver ?? null;
	for (const transceiver of connection.getTransceivers()) {
		guard(transceiver.receiver);
		const kind = transceiver.receiver.track.kind as Kind;
		transceiver.setCodecPreferences(
			preferred(kind, RTCRtpReceiver.getCapabilities(kind)?.codecs ?? [])
		);
	}
	connection.ontrack = ({ receiver, track }) => {
		// A receiver added by the remote description is guarded, then rejected by the check below: there
		// is one audio and two video lines.
		guard(receiver);
		if (receiver === screenReceiver) {
			remoteScreen = track;
			showScreen();
			return;
		}
		playback.arrived(track.kind as Kind, track);
		show();
	};
	connection.onicecandidate = ({ candidate }) => {
		if (!candidate) return;
		hooks.address({
			candidate: candidate.candidate,
			mid: candidate.sdpMid,
			line: candidate.sdpMLineIndex
		});
	};
	// All own ends exist now.
	const guarding = new Guarding(ends);
	const lost = () => {
		guarding.abandon();
		if (!closed) hooks.failed();
	};
	heard((message) => {
		if (message.type === 'guarding' && message.connection === id) guarding.heard();
		if (message.type === 'broken') lost();
	});
	// The worker failed to load or failed outside its streams.
	worker.addEventListener('error', lost, { signal: listening.signal });

	connection.onconnectionstatechange = () => {
		if (connection.connectionState === 'connected') hooks.connected();
		if (connection.connectionState === 'disconnected') hooks.interrupted();
		if (connection.connectionState === 'failed') hooks.failed();
	};

	// Only the encoded source changes; the sender and its transform stay.
	const replaceOn = async (kind: Kind, track: MediaStreamTrack) => {
		const end = connection
			.getTransceivers()
			.find((transceiver) => transceiver.receiver.track.kind === kind);
		await end?.sender.replaceTrack(track);
	};

	const describe = async (offer: boolean) => {
		await guarding.ready();
		// Candidates are gathered from the description on, so servers are set first.
		await configured;
		requireGuarded(connection.getTransceivers());
		await connection.setLocalDescription(
			offer ? await connection.createOffer() : await connection.createAnswer()
		);
		if (!offer) requireAgreed(connection.getTransceivers());
		const sdp = connection.localDescription?.sdp;
		if (!sdp) throw new Error('the browser made no description');
		hooks.description(offer, sdp);
	};

	return {
		offer: () => describe(true),
		async apply(offer, sdp) {
			await guarding.ready();
			await connection.setRemoteDescription({ type: offer ? 'offer' : 'answer', sdp });
			requireGuarded(connection.getTransceivers());
			if (offer) await describe(false);
			else requireAgreed(connection.getTransceivers());
		},
		add: ({ candidate, mid, line }) =>
			usable(candidate, setup.relayOnly)
				? connection.addIceCandidate({ candidate, sdpMid: mid, sdpMLineIndex: line })
				: Promise.resolve(),
		picture: (track) => replaceOn('video', track),
		sound: (track) => replaceOn('audio', track),
		keyFrames: () =>
			keyFramesEncoded(
				connection.getTransceivers().find((t) => t.receiver.track.kind === 'video')?.sender
			),
		async screen(track) {
			await screenSender.replaceTrack(track ? asScreen(track) : idle);
			// Screen encoding: prioritised over the camera, at most 2.5 Mbit/s.
			const parameters = screenSender.getParameters();
			const [encoding] = parameters.encodings;
			if (track && encoding && encoding.maxBitrate !== SCREEN_ENCODING.maxBitrate) {
				Object.assign(encoding, SCREEN_ENCODING);
				await screenSender.setParameters(parameters).catch(() => undefined);
			}
		},
		close() {
			closed = true;
			guarding.abandon();
			listening.abort();
			idle.stop();
			connection.close();
		}
	};
}
