// SPDX-License-Identifier: AGPL-3.0-only

// Current interface language as reactive state: screens reading `locale.m` redraw on change.
// language.ts chooses; catalogs hold the words.

import { en } from './en.ts';
import { keepChoice, loadChoice, resolveCode, type Choice, type Code } from './language.ts';
import type { Messages } from './messages.ts';
import { ru } from './ru.ts';

export const catalogs: Record<Code, Messages> = { ru, en };

const spoken = (): readonly string[] =>
	typeof navigator === 'undefined' ? [] : navigator.languages;

class Locale {
	choice = $state<Choice>(loadChoice());
	/** Browser languages in the user's order. */
	languages = $state.raw<readonly string[]>(spoken());
	code = $derived(resolveCode(this.choice, this.languages));
	m = $derived(catalogs[this.code]);

	choose(choice: Choice): void {
		this.choice = choice;
		keepChoice(choice);
	}

	/** The browser's list changed. */
	refresh(): void {
		this.languages = spoken();
	}
}

export const locale = new Locale();
