// SPDX-License-Identifier: AGPL-3.0-only

// Invitations this tab holds; the core reads links.

import { Invitation, linkProblem, LinkProblem } from '#lib/core/pkg/quorum.js';
import { recall } from './address.ts';

export type Reading =
	{ invitation: Invitation } | { problem: 'missing' | 'damaged' | 'newer' | 'elsewhere' };

/** The invitation to `room`; needs the core loaded. */
export function invitationTo(room: string): Reading {
	const text = recall(room);
	const invitation = Invitation.parse(text);
	if (!invitation) {
		const problem = linkProblem(text);
		if (problem === LinkProblem.Missing) return { problem: 'missing' };
		return { problem: problem === LinkProblem.Newer ? 'newer' : 'damaged' };
	}
	if (invitation.room() !== room) {
		invitation.free();
		return { problem: 'elsewhere' };
	}
	return { invitation };
}
