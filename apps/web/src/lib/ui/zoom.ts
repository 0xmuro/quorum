// SPDX-License-Identifier: AGPL-3.0-only

/** View of a shared screen: scale and pixel offset from centre. */
export interface View {
	scale: number;
	x: number;
	y: number;
}

/** Stage size in pixels. */
export interface Box {
	width: number;
	height: number;
}

export const MIN_SCALE = 1;
export const MAX_SCALE = 4;

/** Keyboard zoom steps. */
const STEPS = [1, 1.5, 2, 3, 4];

export function stepScale(scale: number, direction: 1 | -1): number {
	return direction > 0
		? (STEPS.find((s) => s > scale + 1e-9) ?? MAX_SCALE)
		: ([...STEPS].reverse().find((s) => s < scale - 1e-9) ?? MIN_SCALE);
}

export function clampView(view: View, box: Box): View {
	const scale = Math.min(MAX_SCALE, Math.max(MIN_SCALE, view.scale));
	const reach = (side: number) => ((scale - 1) * side) / 2;
	const within = (value: number, limit: number) => Math.min(limit, Math.max(-limit, value));
	return scale === 1
		? { scale: 1, x: 0, y: 0 }
		: { scale, x: within(view.x, reach(box.width)), y: within(view.y, reach(box.height)) };
}

export function panBy(view: View, dx: number, dy: number, box: Box): View {
	return clampView({ scale: view.scale, x: view.x + dx, y: view.y + dy }, box);
}

/** Zooms to `scale` keeping the picture point under `point` (from stage centre) in place. */
export function zoomAt(view: View, scale: number, point: { x: number; y: number }, box: Box): View {
	const next = Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));
	const ratio = next / view.scale;
	return clampView(
		{
			scale: next,
			x: point.x - (point.x - view.x) * ratio,
			y: point.y - (point.y - view.y) * ratio
		},
		box
	);
}

/** Visible part of the picture as fractions, for the minimap. */
export function miniMap(view: View, box: Box = { width: 1, height: 1 }) {
	const width = 1 / view.scale;
	const height = 1 / view.scale;
	// Stage centre as a fraction of the picture: 0.5 minus the offset over the scaled size.
	const left = 0.5 - view.x / (view.scale * box.width) - width / 2;
	const top = 0.5 - view.y / (view.scale * box.height) - height / 2;
	return { left: Math.max(0, left), top: Math.max(0, top), width, height };
}
