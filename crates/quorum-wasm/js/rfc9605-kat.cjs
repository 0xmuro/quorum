// SPDX-License-Identifier: AGPL-3.0-only
// The RFC 9605 vectors through the WebAssembly build, in Node: the same bytes as native Rust.
//
//   cargo build --release -p quorum-wasm --target wasm32-unknown-unknown
//   wasm-bindgen --target nodejs --out-dir OUT target/wasm32-unknown-unknown/release/quorum_wasm.wasm
//   node crates/quorum-wasm/js/rfc9605-kat.cjs OUT
//
// Not part of the gates yet: it needs `wasm-bindgen-cli`.
'use strict';
const assert = require('node:assert/strict');
const path = require('node:path');
const { SframeReceiver, SframeSender } = require(path.resolve(process.argv[2] ?? 'out', 'quorum_wasm.js'));
const vectors = require('../../../spec/test-vectors/sframe-rfc9605.json');

const hex = (s) => Uint8Array.from(Buffer.from(s, 'hex'));
const toHex = (b) => Buffer.from(b).toString('hex');
const TAG = 16;
let checked = 0;

for (const v of vectors.sframe.filter((x) => x.cipher_suite === 4 || x.cipher_suite === 5)) {
  const [kid, counter] = [BigInt(v.kid), BigInt(v.ctr)];
  const [base, metadata, plain, expected] = [hex(v.base_key), hex(v.metadata), hex(v.pt), hex(v.ct)];

  const sender = new SframeSender(v.cipher_suite, kid, base, counter);
  const offset = sender.nextHeaderLen();
  const frame = new Uint8Array(offset + plain.length + TAG);
  frame.set(plain, offset);
  const length = sender.encrypt(metadata, frame, plain.length);
  assert.equal(length, frame.length);
  assert.equal(toHex(frame), toHex(expected), `suite ${v.cipher_suite}: wrong frame`);

  const receiver = new SframeReceiver(v.cipher_suite, kid, base);
  const wire = Uint8Array.from(expected);
  const start = receiver.decrypt(metadata, wire);
  assert.equal(toHex(wire.slice(start, wire.length - TAG)), toHex(plain), `suite ${v.cipher_suite}: wrong plaintext`);
  // The same frame again is a replay; a damaged one does not open.
  assert.throws(() => receiver.decrypt(metadata, Uint8Array.from(expected)), /already seen/);
  const damaged = Uint8Array.from(expected);
  damaged[damaged.length - 1] ^= 1;
  assert.throws(() => new SframeReceiver(v.cipher_suite, kid, base).decrypt(metadata, damaged), /authentication/);
  checked += 1;
}
assert.throws(() => new SframeSender(1, 0n, hex('00'), 0n), /not supported/);
assert.equal(checked, 2, 'both GCM suites must be covered');
console.log(`rfc9605 vectors through wasm: ${checked} suites ok`);
