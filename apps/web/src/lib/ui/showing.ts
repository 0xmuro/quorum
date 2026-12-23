// SPDX-License-Identifier: AGPL-3.0-only

// Picture and sound take separate elements: a video element given both starts nothing until a
// picture decodes, so a camera that is off would silence the microphone.

/**
 * Gives an element the stream's tracks of one kind. The same tracks are left in place, as a new
 * source restarts the element.
 */
function give(
	element: HTMLMediaElement,
	stream: MediaStream | null,
	kind: 'audio' | 'video'
): void {
	const tracks = stream?.getTracks().filter((track) => track.kind === kind) ?? [];
	const held = element.srcObject instanceof MediaStream ? element.srcObject.getTracks() : [];
	if (tracks.length === held.length && tracks.every((track, at) => held[at] === track)) return;
	element.srcObject = tracks.length > 0 ? new MediaStream(tracks) : null;
}

/** Shows a stream's picture in a muted video element and reports the first frame. */
export function showing(stream: MediaStream | null, first?: () => void) {
	return (video: HTMLVideoElement) => {
		give(video, stream, 'video');
		if (video.srcObject && first) video.requestVideoFrameCallback(() => first());
	};
}

/** Plays a stream's sound. */
export function hearing(stream: MediaStream | null) {
	return (audio: HTMLAudioElement) => give(audio, stream, 'audio');
}
