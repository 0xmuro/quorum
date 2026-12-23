// SPDX-License-Identifier: AGPL-3.0-only

// Interface language: the stored choice, else the first supported browser language. Stored data is
// validated.

export type Code = 'ru' | 'en';
export type Choice = 'system' | Code;

export const codes: readonly Code[] = ['ru', 'en'];

/** Language names in their own language, shown with `lang`. */
export const languageNames: Record<Code, string> = {
	ru: 'Русский', // i18n-exempt: the name of a language is written in that language
	en: 'English'
};

type Kept = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

const KEY = 'quorum.language';

/** First supported language of the list, else English. */
export function systemCode(languages: readonly string[]): Code {
	for (const tag of languages) {
		const base = tag.toLowerCase().split('-')[0];
		const known = codes.find((code) => code === base);
		if (known) return known;
	}
	return 'en';
}

export function resolveCode(choice: Choice, languages: readonly string[]): Code {
	return choice === 'system' ? systemCode(languages) : choice;
}

function isChoice(value: unknown): value is Choice {
	return value === 'system' || codes.some((code) => code === value);
}

export function loadChoice(storage?: Kept): Choice {
	try {
		const kept: unknown = (storage ?? localStorage).getItem(KEY);
		return isChoice(kept) ? kept : 'system';
	} catch {
		return 'system';
	}
}

/** Following the system stores nothing. */
export function keepChoice(choice: Choice, storage?: Kept): void {
	try {
		if (choice === 'system') (storage ?? localStorage).removeItem(KEY);
		else (storage ?? localStorage).setItem(KEY, choice);
	} catch {
		// Without storage the choice ends with the page.
	}
}
