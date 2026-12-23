// SPDX-License-Identifier: AGPL-3.0-only

// A document shown as such: the presenter's page renders a PDF one page at a time to a canvas and
// sends it as its screen through the usual frame transform. Others see pages without a desktop;
// server and relay never see the file, and only its owner parses it.
//
// pdf.js (Mozilla) reads the PDF, loaded on first use: it parses in its own worker and runs no
// string as code. A canvas yields frames only when drawn and an encoder sharpens over frames, so
// the page is redrawn five times a second; drawn once, text was blurred and pages were lost.

import { trustedScriptUrl } from '#lib/trusted.ts';

/** Sent size; a page is fitted into it. */
export const DOCUMENT_SIZE = { width: 1920, height: 1080 } as const;
/** Redraw rate. */
const FPS = 5;
/** pdf.js fonts, character maps and decoders (tools/pdfjs-assets.mjs). */
const ASSETS = '/pdfjs/';
/** Maximum file size. */
export const MAX_DOCUMENT_BYTES = 100 * 1024 * 1024;
/** Colour around a page. */
const BACKDROP = '#2b2b2b';

export class DocumentError extends Error {
	constructor(readonly reason: 'too_big' | 'unreadable' | 'empty' | 'unsupported') {
		super(`the document is ${reason}`);
	}
}

/** A shown document: picture, page count and current page. */
export interface ShownDocument {
	readonly track: MediaStreamTrack;
	readonly pages: number;
	readonly page: number;
	/** Shows page `page` (from 1), clamped; resolves once drawn. */
	go(page: number): Promise<void>;
	stop(): void;
}

/** Opens a PDF and draws its first page. */
export async function openDocument(file: File): Promise<ShownDocument> {
	if (file.size > MAX_DOCUMENT_BYTES) throw new DocumentError('too_big');
	const [pdfjs, { default: workerUrl }, { default: rendererUrl }] = await Promise.all([
		import('pdfjs-dist'),
		import('pdfjs-dist/build/pdf.worker.min.mjs?url'),
		import('pdfjs-dist/build/pdf.renderer.min.mjs?url')
	]);
	// The parsing and rendering workers are this server's files, under the single Trusted Types
	// policy. Neither reaches page storage or the room worker's keys.
	const worker = new Worker(trustedScriptUrl(workerUrl), { type: 'module' });
	const renderer = new Worker(trustedScriptUrl(rendererUrl), { type: 'module' });
	pdfjs.GlobalWorkerOptions.rendererPorts = [renderer];
	const port = pdfjs.PDFWorker.create({ port: worker });
	let task: ReturnType<typeof pdfjs.getDocument> | null = null;
	let pdf: Awaited<ReturnType<typeof pdfjs.getDocument>['promise']>;
	try {
		task = pdfjs.getDocument({
			data: new Uint8Array(await file.arrayBuffer()),
			worker: port,
			enableXfa: false,
			standardFontDataUrl: `${ASSETS}standard_fonts/`,
			cMapUrl: `${ASSETS}cmaps/`,
			cMapPacked: true,
			wasmUrl: `${ASSETS}wasm/`,
			useSystemFonts: true
		});
		pdf = await task.promise;
	} catch {
		void task?.destroy();
		port.destroy();
		worker.terminate();
		renderer.terminate();
		throw new DocumentError('unreadable');
	}
	if (pdf.numPages < 1) {
		void task.destroy();
		port.destroy();
		worker.terminate();
		renderer.terminate();
		throw new DocumentError('empty');
	}

	const canvas = document.createElement('canvas');
	canvas.width = DOCUMENT_SIZE.width;
	canvas.height = DOCUMENT_SIZE.height;
	const context = canvas.getContext('2d', { alpha: false });
	if (!context) throw new DocumentError('unreadable');
	let shown: HTMLCanvasElement | null = null;
	const draw = () => {
		context.fillStyle = BACKDROP;
		context.fillRect(0, 0, canvas.width, canvas.height);
		if (!shown) return;
		const x = Math.round((canvas.width - shown.width) / 2);
		const y = Math.round((canvas.height - shown.height) / 2);
		context.drawImage(shown, x, y);
	};
	draw();
	const [track] = canvas.captureStream(FPS).getVideoTracks();
	if (!track) throw new DocumentError('unreadable');
	const again = setInterval(draw, 1000 / FPS);

	let page = 1;
	// Neighbouring pages are pre-rendered so that turning is immediate. Three are kept; one renders at
	// a time and a turn waits for it.
	const kept = new Map<number, HTMLCanvasElement>();
	let drawing = Promise.resolve();
	const render = async (number: number): Promise<HTMLCanvasElement> => {
		const one = await pdf.getPage(number);
		const natural = one.getViewport({ scale: 1 });
		const scale = Math.min(canvas.width / natural.width, canvas.height / natural.height);
		const viewport = one.getViewport({ scale });
		const target = document.createElement('canvas');
		target.width = Math.floor(viewport.width);
		target.height = Math.floor(viewport.height);
		const drawn = one.render({ canvas: target, viewport, background: '#ffffff' });
		// Render only in the worker: what an untrusted file does with fonts and images must not run where
		// the page keeps its seeds. pdf.js would fall back to this thread, so this is checked before any
		// page.
		if (!drawn.isWorkerRendering) {
			drawn.cancel();
			throw new DocumentError('unsupported');
		}
		await drawn.promise;
		one.cleanup();
		return target;
	};
	const ahead = (around: number) => {
		for (const number of [around + 1, around - 1]) {
			if (number < 1 || number > pdf.numPages || kept.has(number)) continue;
			drawing = drawing
				.then(async () => {
					if (stopped || kept.has(number) || Math.abs(number - page) > 1) return;
					kept.set(number, await render(number));
				})
				.catch(() => undefined);
		}
	};
	const go = (number: number) => {
		const wanted = Math.min(Math.max(1, Math.trunc(number) || 1), pdf.numPages);
		const turned = drawing.then(async () => {
			if (stopped) return;
			const target = kept.get(wanted) ?? (await render(wanted));
			kept.set(wanted, target);
			shown = target;
			draw();
			page = wanted;
			for (const number of kept.keys())
				if (Math.abs(number - wanted) > 1) kept.delete(number);
		});
		drawing = turned.then(
			() => ahead(wanted),
			() => undefined
		);
		return turned;
	};
	let stopped = false;
	await go(1);
	return {
		track,
		pages: pdf.numPages,
		get page() {
			return page;
		},
		go,
		stop() {
			if (stopped) return;
			stopped = true;
			clearInterval(again);
			track.stop();
			void task?.destroy();
			port.destroy();
			worker.terminate();
			renderer.terminate();
		}
	};
}
