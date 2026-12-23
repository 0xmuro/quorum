// SPDX-License-Identifier: AGPL-3.0-only

// The page enforces Trusted Types. This is its only policy and vouches only for addresses of its
// own server. Svelte adds `svelte-trusted-html`; quorum-edge allows no others.

export const POLICY_NAME = 'quorum-scripts';

interface Factory {
	createPolicy(
		name: string,
		rules: { createScriptURL(input: string): string }
	): { createScriptURL(input: string): unknown };
}

let policy: ReturnType<Factory['createPolicy']> | undefined;

/**
 * Whether `address` is a file of this server, not merely same-origin: a `blob:` shares its
 * creator's origin.
 */
function ours(address: string): boolean {
	const url = new URL(address, location.href);
	return url.protocol === location.protocol && url.origin === location.origin;
}

/**
 * A script URL of this server for a worker constructor; a plain string without Trusted Types.
 *
 * @throws {Error} for other addresses
 */
export function trustedScriptUrl(address: string): string {
	const url = new URL(address, location.href);
	if (!ours(address)) throw new Error('a script of another origin');
	const factory = (globalThis as { trustedTypes?: Factory }).trustedTypes;
	if (!factory) return url.href;
	policy ??= factory.createPolicy(POLICY_NAME, {
		createScriptURL(input) {
			if (!ours(input)) throw new Error('a script of another origin');
			return input;
		}
	});
	// A TrustedScriptURL, which the constructor accepts although its type does not say so.
	return policy.createScriptURL(url.href) as string;
}
