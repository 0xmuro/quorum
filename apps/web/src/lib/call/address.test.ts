// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import { carriesInvitation, recall, takeInvitation, takePasted } from './address.ts';

function taking(pathname: string, hash: string, search = ''): string[] {
	const replaced: string[] = [];
	takeInvitation({ pathname, search, hash }, (url) => replaced.push(url));
	return replaced;
}

describe('the fragment of a room address', () => {
	it('is kept in memory and removed from the address', () => {
		expect(taking('/r/aaaa', '#secret', '?x=1')).toEqual(['/r/aaaa?x=1']);
		expect(recall('aaaa')).toBe('#secret');
		expect(taking('/under/a/base/r/bbbb/', '#other')).toEqual(['/under/a/base/r/bbbb/']);
		expect(recall('bbbb')).toBe('#other');
	});

	it('leaves other addresses and addresses without one alone', () => {
		for (const [pathname, hash] of [
			['/', '#secret'],
			['/about', '#part'],
			['/r/', '#secret'],
			['/r/cccc/more', '#secret'],
			['/r/cccc', '']
		]) {
			expect(taking(pathname, hash)).toEqual([]);
			expect(carriesInvitation({ pathname, search: '', hash })).toBe(false);
		}
		expect(recall('cccc')).toBe('');
		expect(carriesInvitation({ pathname: '/r/cccc', search: '', hash: '#x' })).toBe(true);
	});
});

describe('a pasted link', () => {
	const here = 'https://calls.example';

	it('gives its room and keeps its secrets in memory', () => {
		expect(takePasted(`  ${here}/r/dddd#secret \n`, here)).toEqual({ room: 'dddd' });
		expect(recall('dddd')).toBe('#secret');
		expect(takePasted('/r/eeee#other', here)).toEqual({ room: 'eeee' });
	});

	it('of another server is refused before anything of it is kept', () => {
		for (const text of [
			'https://elsewhere.example/r/ffff#secret',
			'http://calls.example/r/ffff#secret',
			'//elsewhere.example/r/ffff#secret'
		]) {
			expect(takePasted(text, here), text).toBe('foreign');
		}
		expect(recall('ffff')).toBe('');
	});

	it('that is no invitation gives nothing', () => {
		for (const text of ['', 'words', `${here}/r/gggg`, `${here}/about#part`, 'https://']) {
			expect(takePasted(text, here), text).toBeNull();
		}
	});
});
