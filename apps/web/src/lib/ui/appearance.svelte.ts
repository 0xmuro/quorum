// SPDX-License-Identifier: AGPL-3.0-only

// Current theme as reactive state, from the root element's `data-theme`; the choice is
// appearance.ts.

import { applyTheme, keepTheme, loadTheme, type Theme } from './appearance.ts';

class Appearance {
	theme = $state<Theme>(loadTheme());

	choose(theme: Theme): void {
		this.theme = theme;
		keepTheme(theme);
		applyTheme(theme, document.documentElement);
	}
}

export const appearance = new Appearance();
