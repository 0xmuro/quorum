// SPDX-License-Identifier: AGPL-3.0-only

import type { ClientInit } from '@sveltejs/kit/hooks';
import { carriesInvitation, takeInvitation } from '#lib/call/address.ts';
import { applyTheme, loadTheme } from '#lib/ui/appearance.ts';

// Runs before the router reads the address.
export const init: ClientInit = () => {
	// The chosen theme applies before the first paint.
	applyTheme(loadTheme(), document.documentElement);
	takeInvitation(location, (url) => {
		// The native method: the router does not watch history yet, and its stored state for the entry
		// goes too.
		History.prototype.replaceState.call(history, null, '', url);
	});
	// A link to the current room changes only the fragment, so reload to read it here.
	addEventListener('hashchange', () => {
		if (carriesInvitation(location)) location.reload();
	});
};
