// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from 'vitest';
import limits from '../../../../../spec/limits.txt?raw';
import { HEARTBEAT_MS } from './phoenix.ts';

describe('the signalling socket', () => {
	it('speaks as often as the server counts on', () => {
		const said = /^socket_heartbeat_ms (\d+)$/m.exec(limits)?.[1];
		expect(HEARTBEAT_MS).toBe(Number(said));
	});
});
