// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { ariaKeys, keysLabel, keysOf, shortcutOf, usesCommand, type Press } from './shortcuts.ts';

const press = (key: string, part: Partial<Press> = {}): Press => ({
	key,
	ctrlKey: false,
	metaKey: false,
	altKey: false,
	shiftKey: false,
	repeat: false,
	...part
});

describe('the shortcuts of a call', () => {
	it('are the microphone and the camera, with Control or with Command, either case of the letter', () => {
		expect(shortcutOf(press('d', { ctrlKey: true }))).toBe('microphone');
		expect(shortcutOf(press('D', { ctrlKey: true }))).toBe('microphone');
		expect(shortcutOf(press('e', { metaKey: true }))).toBe('camera');
		expect(shortcutOf(press('E', { metaKey: true }))).toBe('camera');
	});

	it('are not a letter alone, which belongs to whoever is typing or reading', () => {
		expect(shortcutOf(press('d'))).toBeNull();
		expect(shortcutOf(press('e'))).toBeNull();
	});

	it('are not a held key repeating, nor a press with another modifier, nor both of Control and Command', () => {
		expect(shortcutOf(press('d', { ctrlKey: true, repeat: true }))).toBeNull();
		expect(shortcutOf(press('d', { ctrlKey: true, altKey: true }))).toBeNull();
		expect(shortcutOf(press('d', { ctrlKey: true, shiftKey: true }))).toBeNull();
		expect(shortcutOf(press('d', { ctrlKey: true, metaKey: true }))).toBeNull();
	});

	it('are not another letter', () => {
		expect(shortcutOf(press('f', { ctrlKey: true }))).toBeNull();
		expect(shortcutOf(press('Dead', { ctrlKey: true }))).toBeNull();
	});

	it('are named with the keys of the system and with both for a reader', () => {
		expect(keysOf('microphone', false)).toEqual(['Ctrl', 'D']);
		expect(keysOf('camera', true)).toEqual(['⌘', 'E']);
		expect(ariaKeys('microphone')).toBe('Control+D Meta+D');
		expect(keysLabel('microphone', false)).toBe('Ctrl+D');
		expect(keysLabel('camera', true)).toBe('⌘E');
	});

	it('know a Mac and an iPad from other systems', () => {
		expect(usesCommand('MacIntel')).toBe(true);
		expect(usesCommand('iPhone')).toBe(true);
		expect(usesCommand('', 'Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X)')).toBe(true);
		expect(usesCommand('Win32')).toBe(false);
		expect(usesCommand('Linux x86_64')).toBe(false);
	});
});
