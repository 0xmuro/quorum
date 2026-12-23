<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- A presented screen with zoom and pan, full screen and its own window. The stream stays; only
     its display changes. -->
<script lang="ts">
	import { SvelteMap } from 'svelte/reactivity';
	import Icon from './Icon.svelte';
	import { locale } from '#lib/i18n/index.svelte.ts';
	import { showing } from './showing.ts';
	import { clampView, miniMap, panBy, stepScale, zoomAt, type Box, type View } from './zoom.ts';

	interface Props {
		stream: MediaStream | null;
		label: string;
		paused: boolean;
		/** Replaces the own-window button; the parent calls it from its menu. */
		pip?: () => Promise<void>;
	}

	let { stream, label, paused, pip = $bindable() }: Props = $props();
	const m = $derived(locale.m);

	/** How long the controls stay after the last movement. */
	const TOOLS_MS = 3_000;
	/** Wheel delta of one pinch step (browsers send pinch as Ctrl+wheel). */
	const WHEEL_STEP = 0.01;

	let stage = $state<HTMLElement>();
	let video = $state<HTMLVideoElement>();
	let view = $state<View>({ scale: 1, x: 0, y: 0 });
	let toolsOn = $state(true);
	let full = $state(false);
	let hide: ReturnType<typeof setTimeout> | undefined;

	const box = (): Box => ({
		width: stage?.clientWidth || 1,
		height: stage?.clientHeight || 1
	});
	const percent = $derived(Math.round(view.scale * 100));
	const map = $derived(miniMap(view, box()));

	const canFullscreen = $derived(
		typeof document !== 'undefined' &&
			Boolean(
				document.fullscreenEnabled ||
				(document as FullscreenDocument).webkitFullscreenEnabled
			)
	);
	interface FullscreenDocument extends Document {
		webkitFullscreenEnabled?: boolean;
		webkitFullscreenElement?: Element | null;
		webkitExitFullscreen?: () => Promise<void>;
	}
	interface FullscreenElement extends HTMLElement {
		webkitRequestFullscreen?: () => Promise<void>;
	}

	/** Shows the controls and hides them later unless hovered. */
	function wake() {
		toolsOn = true;
		clearTimeout(hide);
		hide = setTimeout(() => (toolsOn = false), TOOLS_MS);
	}

	function set(next: View) {
		view = clampView(next, box());
	}

	function zoom(direction: 1 | -1) {
		set(zoomAt(view, stepScale(view.scale, direction), { x: 0, y: 0 }, box()));
	}

	async function toggleFullscreen() {
		const doc = document as FullscreenDocument;
		const open = doc.fullscreenElement ?? doc.webkitFullscreenElement;
		if (open) {
			await (doc.exitFullscreen?.() ?? doc.webkitExitFullscreen?.());
			return;
		}
		const element: FullscreenElement | undefined = stage;
		await (element?.requestFullscreen?.() ?? element?.webkitRequestFullscreen?.());
	}

	async function pictureInPicture() {
		if (!video) return;
		if (document.pictureInPictureElement) await document.exitPictureInPicture();
		else await video.requestPictureInPicture();
	}

	// One pointer pans, two pinch.
	const pointers = new SvelteMap<number, { x: number; y: number }>();
	let pinchStart: { distance: number; scale: number } | null = null;

	const centred = (event: { clientX: number; clientY: number }) => {
		const rect = stage?.getBoundingClientRect();
		return rect
			? {
					x: event.clientX - rect.left - rect.width / 2,
					y: event.clientY - rect.top - rect.height / 2
				}
			: { x: 0, y: 0 };
	};
	const distance = () => {
		const [a, b] = [...pointers.values()];
		return a && b ? Math.hypot(a.x - b.x, a.y - b.y) : 0;
	};

	function down(event: PointerEvent) {
		if ((event.target as Element).closest('.presentation__tools')) return;
		pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
		stage?.setPointerCapture(event.pointerId);
		if (pointers.size === 2) pinchStart = { distance: distance(), scale: view.scale };
		wake();
	}

	function move(event: PointerEvent) {
		wake();
		const was = pointers.get(event.pointerId);
		if (!was) return;
		pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
		if (pointers.size === 2 && pinchStart && pinchStart.distance > 0) {
			const [a, b] = [...pointers.values()];
			const middle =
				a && b
					? centred({ clientX: (a.x + b.x) / 2, clientY: (a.y + b.y) / 2 })
					: { x: 0, y: 0 };
			set(zoomAt(view, (pinchStart.scale * distance()) / pinchStart.distance, middle, box()));
		} else if (pointers.size === 1) {
			set(panBy(view, event.clientX - was.x, event.clientY - was.y, box()));
		}
	}

	function up(event: PointerEvent) {
		pointers.delete(event.pointerId);
		if (pointers.size < 2) pinchStart = null;
	}

	function wheel(event: WheelEvent) {
		// A plain wheel scrolls; a trackpad pinch or Ctrl+wheel zooms.
		if (!event.ctrlKey) return;
		event.preventDefault();
		set(zoomAt(view, view.scale * (1 - event.deltaY * WHEEL_STEP), centred(event), box()));
	}

	function key(event: KeyboardEvent) {
		if (event.key === '+' || event.key === '=') zoom(1);
		else if (event.key === '-') zoom(-1);
		else if (event.key === '0') set({ scale: 1, x: 0, y: 0 });
		else if (view.scale > 1 && event.key.startsWith('Arrow')) {
			const step = 40;
			const by = {
				ArrowLeft: [step, 0],
				ArrowRight: [-step, 0],
				ArrowUp: [0, step],
				ArrowDown: [0, -step]
			}[event.key];
			if (!by) return;
			set(panBy(view, by[0] ?? 0, by[1] ?? 0, box()));
		} else return;
		event.preventDefault();
	}

	/** Attached by hand, since a zooming wheel listener must not be passive. */
	function interact(element: HTMLElement) {
		const off = new AbortController();
		const on = <K extends keyof HTMLElementEventMap>(
			type: K,
			handler: (event: HTMLElementEventMap[K]) => void,
			options: AddEventListenerOptions = {}
		) => element.addEventListener(type, handler, { ...options, signal: off.signal });
		on('pointerdown', down);
		on('pointermove', move);
		on('pointerup', up);
		on('pointercancel', up);
		on('wheel', wheel, { passive: false });
		on('dblclick', () => set({ scale: 1, x: 0, y: 0 }));
		on('keydown', key);
		on('focusin', wake);
		return () => off.abort();
	}

	$effect(() => {
		pip = pictureInPicture;
		const changed = () => {
			const doc = document as FullscreenDocument;
			full = Boolean(doc.fullscreenElement ?? doc.webkitFullscreenElement);
			// Keep the pan within the new stage size.
			set(view);
		};
		document.addEventListener('fullscreenchange', changed);
		document.addEventListener('webkitfullscreenchange', changed);
		wake();
		return () => {
			document.removeEventListener('fullscreenchange', changed);
			document.removeEventListener('webkitfullscreenchange', changed);
			clearTimeout(hide);
		};
	});
</script>

<!-- Keyboard zoom and pan need focus. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
	role="application"
	class="presentation"
	class:presentation--zoomed={view.scale > 1}
	data-testid="presentation"
	aria-label={label}
	bind:this={stage}
	{@attach interact}
	tabindex="0"
>
	<video
		data-testid="presentation-video"
		autoplay
		playsinline
		muted
		bind:this={video}
		style:transform={`translate(${view.x}px, ${view.y}px) scale(${view.scale})`}
		{@attach showing(stream)}
	></video>
	<span class="tile__name"><bdi>{label}</bdi></span>
	{#if paused}
		<span class="tile__state" data-testid="presentation-paused">
			{m.call.presentationPaused}
		</span>
	{/if}
	<div
		class="presentation__tools"
		class:presentation__tools--hidden={!toolsOn}
		role="toolbar"
		aria-label={m.call.showTools}
		data-testid="presentation-tools"
	>
		<button
			type="button"
			class="icon presentation__zoom-key"
			data-testid="zoom-out"
			aria-label={m.call.zoomOut}
			title={m.call.zoomOut}
			disabled={view.scale <= 1}
			onclick={() => zoom(-1)}
		>
			<Icon name="magnifying-glass-minus" />
		</button>
		<button
			type="button"
			class="icon presentation__zoom-key"
			data-testid="zoom-in"
			aria-label={m.call.zoomIn}
			title={m.call.zoomIn}
			disabled={view.scale >= 4}
			onclick={() => zoom(1)}
		>
			<Icon name="magnifying-glass-plus" />
		</button>
		<span class="presentation__zoom" role="status" data-testid="zoom-level">
			{m.call.zoomLevel(percent)}
		</span>
		{#if canFullscreen}
			<button
				type="button"
				class="icon"
				data-testid="fullscreen"
				aria-label={full ? m.call.exitFullscreen : m.call.fullscreen}
				title={full ? m.call.exitFullscreen : m.call.fullscreen}
				aria-pressed={full}
				onclick={() => void toggleFullscreen()}
			>
				<Icon name={full ? 'arrows-in' : 'arrows-out'} />
			</button>
		{/if}
	</div>
	{#if view.scale > 1}
		<span class="presentation__map" aria-hidden="true" data-testid="zoom-map">
			<span
				style:left={`${map.left * 100}%`}
				style:top={`${map.top * 100}%`}
				style:width={`${map.width * 100}%`}
				style:height={`${map.height * 100}%`}
			></span>
		</span>
		<span class="presentation__hint">{m.call.zoomHint}</span>
	{/if}
</div>
