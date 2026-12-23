// SPDX-License-Identifier: AGPL-3.0-only

/** How long after enabling the camera without a key frame leaving before reporting it unseen. */
export const SEEN_LIMIT_MS = 6_000;

/**
 * Delay after a key frame left until others have the picture: relay and decoding (up to 0.55 s
 * more at 150 ms round trip).
 */
export const SEEN_GRACE_MS = 600;

/**
 * Key frames encoded so far over all layers; 0 if not reported. The others request one for a
 * new picture, so one leaving after the press is the first sign they get it.
 */
export async function keyFramesEncoded(sender: RTCRtpSender | undefined): Promise<number> {
	if (!sender) return 0;
	let total = 0;
	(await sender.getStats()).forEach(
		(row: RTCStats & { kind?: string; keyFramesEncoded?: number }) => {
			if (row.type === 'outbound-rtp' && row.kind === 'video')
				total += row.keyFramesEncoded ?? 0;
		}
	);
	return total;
}

/**
 * State of an enabled camera: `seen` once a key frame left after the press (`before` then,
 * `now` now), `unseen` after [`SEEN_LIMIT_MS`] without, else `waiting`.
 */
export function pictureState(
	before: number,
	now: number,
	elapsedMs: number
): 'waiting' | 'seen' | 'unseen' {
	if (now > before) return 'seen';
	return elapsedMs >= SEEN_LIMIT_MS ? 'unseen' : 'waiting';
}
