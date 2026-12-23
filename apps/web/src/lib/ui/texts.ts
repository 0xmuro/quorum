// SPDX-License-Identifier: AGPL-3.0-only

// Words for call states. Core and room decide what happened; this gives each a `code` for test rigs
// and text from the given language catalog (lib/i18n). Names get no gender.

import type { CallView } from '#lib/call/host.ts';
import type { Lost, Problem } from '#lib/call/session.svelte.ts';
import { CallPhase, Failure, PeerStatus } from '#lib/core/pkg/quorum.js';
import type { LinkProblem, Messages } from '#lib/i18n/messages.ts';

export type { LinkProblem };

export type Stay =
	'idle' | 'joining' | 'waiting' | 'agreeing' | 'alone' | 'connecting' | 'connected';

export function stayOf(view: CallView): Stay {
	if (view.phase === CallPhase.Idle) return 'idle';
	if (view.phase === CallPhase.Joining) return 'joining';
	if (view.waiting && view.secured === null) return 'waiting';
	if (view.peer === PeerStatus.Alone) {
		return view.others > 0 && view.secured === null ? 'agreeing' : 'alone';
	}
	return view.peer === PeerStatus.Connecting ? 'connecting' : 'connected';
}

export function stayText(m: Messages, stay: Stay, closed: boolean): string {
	switch (stay) {
		case 'idle':
			return m.stay.idle;
		case 'joining':
			return m.stay.joining;
		case 'waiting':
			return closed ? m.stay.waitingClosed : m.stay.waitingOpen;
		case 'agreeing':
			return m.stay.agreeing;
		case 'alone':
			return m.stay.alone;
		case 'connecting':
			return m.stay.connecting;
		case 'connected':
			return m.stay.connected;
	}
}

/** A problem: code and text. */
export interface Trouble {
	code: string;
	text: string;
	/** Settings section that can fix it by choosing a device. */
	section?: 'sound' | 'video';
}

export function linkTrouble(m: Messages, problem: LinkProblem): Trouble {
	return { code: `link:${problem}`, text: m.problems.links[problem] };
}

/** Peer connection failures. */
const peerFailures: Failure[] = [Failure.PeerTimedOut, Failure.MediaFailed];

/** The gravest current problem, or `null`. */
export function troubleOf(
	m: Messages,
	problem: Problem | null,
	view: CallView,
	closed: boolean,
	relayOnly: boolean
): Trouble | null {
	if (problem) return { code: `session:${problem}`, text: m.problems.session[problem] };
	if (view.problem) {
		const organizer = closed && view.problem === 'noAnswer';
		const text = organizer ? m.problems.organizerNoAnswer : m.problems.rooms[view.problem];
		return { code: `room:${view.problem}`, text };
	}
	if (view.failure === Failure.None) return null;
	const peer = peerFailures.includes(view.failure);
	const parts = [m.problems.failures[view.failure]];
	if (peer && view.secured !== null) parts.push(m.problems.retry);
	if (peer && relayOnly) parts.push(m.problems.relay);
	return { code: `failure:${Failure[view.failure]}`, text: parts.join(' ') };
}

export function controlLostTrouble(m: Messages): Trouble {
	return { code: 'control:lost', text: m.problems.controlLost };
}

/** A device lost in use: named, with a request to choose another. */
export function lostTrouble(m: Messages, lost: Lost): Trouble {
	return {
		code: 'device:lost',
		text: m.problems.lost(lost.kind, lost.name),
		section: lost.kind === 'camera' ? 'video' : 'sound'
	};
}

/** Label of the microphone test button by phase. */
export function testLabel(m: Messages, phase: 'recording' | 'playing' | null): string {
	if (phase === 'recording') return m.settings.record.recording;
	if (phase === 'playing') return m.settings.record.playing;
	return m.settings.record.idle;
}

/** Why settings show no devices: not asked yet, or denied. */
export function accessText(m: Messages, denied: boolean): string {
	return denied ? m.settings.deniedAccess : m.settings.askAccess;
}

/** Call duration, `mm:ss` or with hours. */
export function elapsed(ms: number): string {
	const total = Math.max(0, Math.floor(ms / 1000));
	const two = (part: number) => String(part).padStart(2, '0');
	const hours = Math.floor(total / 3600);
	const rest = `${two(Math.floor(total / 60) % 60)}:${two(total % 60)}`;
	return hours > 0 ? `${hours}:${rest}` : rest;
}
