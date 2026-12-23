// SPDX-License-Identifier: AGPL-3.0-only

// Call shortcuts for microphone and camera: the command modifier and a letter. A modified key does
// not trap typists or screen reader users (WCAG 2.1.4); they are announced with `aria-keyshortcuts`
// and in settings.

export type Shortcut = 'microphone' | 'camera';

const letters: Record<Shortcut, string> = { microphone: 'd', camera: 'e' };

/** Used part of a keyboard event. */
export interface Press {
	key: string;
	ctrlKey: boolean;
	metaKey: boolean;
	altKey: boolean;
	shiftKey: boolean;
	repeat: boolean;
}

/** The shortcut of a press, if any; no auto-repeat or extra modifiers. */
export function shortcutOf(press: Press): Shortcut | null {
	if (press.repeat || press.altKey || press.shiftKey) return null;
	if (press.ctrlKey === press.metaKey) return null;
	const key = press.key.toLowerCase();
	if (key === letters.microphone) return 'microphone';
	if (key === letters.camera) return 'camera';
	return null;
}

/** Whether the modifier is Command (Mac, iPad). */
export function usesCommand(platform: string, agent = ''): boolean {
	return /mac|iphone|ipad/i.test(platform) || /iphone|ipad/i.test(agent);
}

/** Key caps, e.g. ["Ctrl", "D"] or ["⌘", "D"]. */
export function keysOf(shortcut: Shortcut, command: boolean): [string, string] {
	return [command ? '⌘' : 'Ctrl', letters[shortcut].toUpperCase()];
}

/** Hint text, "Ctrl+D" or "⌘D". */
export function keysLabel(shortcut: Shortcut, command: boolean): string {
	const [modifier, letter] = keysOf(shortcut, command);
	return command ? `${modifier}${letter}` : `${modifier}+${letter}`;
}

/** ARIA value naming both modifiers, "Control+D Meta+D". */
export function ariaKeys(shortcut: Shortcut): string {
	const letter = letters[shortcut].toUpperCase();
	return `Control+${letter} Meta+${letter}`;
}
