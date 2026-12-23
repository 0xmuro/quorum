// SPDX-License-Identifier: AGPL-3.0-only

// Picture sent while the camera is off, as the connection needs one: black, once a second. The
// camera is released.

export interface Blank {
	track: MediaStreamTrack;
	stop(): void;
}

const WIDTH = 640;
const HEIGHT = 360;
const EVERY_MS = 1000;

export function blankPicture(): Blank {
	const canvas = Object.assign(document.createElement('canvas'), {
		width: WIDTH,
		height: HEIGHT
	});
	const paint = canvas.getContext('2d');
	const [track] = canvas.captureStream().getVideoTracks();
	// A frame is captured on drawing; an untouched canvas is black.
	const draw = () => paint?.fillRect(0, 0, WIDTH, HEIGHT);
	draw();
	const timer = setInterval(draw, EVERY_MS);
	return {
		track,
		stop() {
			clearInterval(timer);
			track.stop();
		}
	};
}
