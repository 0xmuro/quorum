// SPDX-License-Identifier: AGPL-3.0-only

// Theme: system, light or dark, stored per browser; the call stage is always dark. Stored data is
// validated.

export type Theme = 'system' | 'light' | 'dark';

export const themes: readonly Theme[] = ['system', 'light', 'dark'];

type Kept = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

const KEY = 'quorum.theme';

function isTheme(value: unknown): value is Theme {
	return themes.some((theme) => theme === value);
}

export function loadTheme(storage?: Kept): Theme {
	try {
		const kept: unknown = (storage ?? localStorage).getItem(KEY);
		return isTheme(kept) ? kept : 'system';
	} catch {
		return 'system';
	}
}

export function keepTheme(theme: Theme, storage?: Kept): void {
	try {
		if (theme === 'system') (storage ?? localStorage).removeItem(KEY);
		else (storage ?? localStorage).setItem(KEY, theme);
	} catch {
		// Without storage the choice ends with the page.
	}
}

/** Sets `data-theme` on the root; without it the system decides. */
export function applyTheme(theme: Theme, root: { dataset: DOMStringMap }): void {
	if (theme === 'system') delete root.dataset.theme;
	else root.dataset.theme = theme;
}
