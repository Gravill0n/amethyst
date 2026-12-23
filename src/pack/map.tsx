// A PopTracker 0.35.4 map widget (ui/mapwidget.cpp `MapWidget::render`, :287-392): the map image
// fitted in its box, glows first, then each visible pin in its shape and state colours.
import {
	type KeyboardEvent,
	type PointerEvent,
	useEffect,
	useId,
	useLayoutEffect,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import type { ItemButton, PackState, PackUi } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { HIGHLIGHT_COLORS, pinColors } from "./colors.ts";
import {
	dragPan,
	type MapStore,
	mapHint,
	type Size,
	UNZOOMED,
	view,
	type Zoom,
	zoomAt,
} from "./mapview.ts";
import { LocationPopover, type SectionButton } from "./popover.tsx";

export type Pin = PackUi["pins"][string][number];

/** Each pin as `location#n`, n counting that location's earlier pins on the map: unlike an
 * index, a new UI can't point it at another location. */
export function pinIds(pins: Pin[]): string[] {
	const count = new Map<string, number>();
	return pins.map((p) => {
		const n = count.get(p.location) ?? 0;
		count.set(p.location, n + 1);
		return `${p.location}#${n}`;
	});
}
type Pt = [number, number];

/** `drawRectGlow` & co. reach this many screen px past the pin. */
const GLOW = 10;
/** Screen px a press may move and still be a click. */
const SLOP = 3;

/** The pin's border outline, inner outline, and its top, left, bottom, right triangles
 * (drawhelper.cpp `drawRect`, `drawDiamond`, `drawTrapezoid`), in image px; `u` is image px per
 * screen px. Sizes follow `calculateLocationScreenRect` (mapwidget.cpp:458-475): fixed on screen. */
export function pinGeometry(pin: Pin, base: number, u: number) {
	const s = Math.max(1, Math.round(pin.size / base)) * u;
	let bs = Math.round(pin.border / base);
	if (bs < 1 && pin.border > 0) bs = 1;
	const b = bs * u;
	const [l, t, r, btm] = [
		pin.x - s / 2,
		pin.y - s / 2,
		pin.x + s / 2,
		pin.y + s / 2,
	];
	const c: Pt = [pin.x, pin.y];
	if (pin.shape === "diamond") {
		const [T, L, B, R]: Pt[] = [
			[pin.x, t],
			[l, pin.y],
			[pin.x, btm],
			[r, pin.y],
		];
		return {
			outer: [
				[l - b, pin.y],
				[pin.x, t - b],
				[r + b, pin.y],
				[pin.x, btm + b],
			] as Pt[],
			inner: [L, T, R, B],
			parts: [
				[c, T, L],
				[L, B, c],
				[R, c, B],
				[T, c, R],
			],
		};
	}
	if (pin.shape === "trapezoid") {
		const ol = l - b;
		const ow = s + 2 * b;
		const x2 = ol + ow / 4 + b;
		const x4 = ol + (3 * ow) / 4 - b;
		return {
			outer: [
				[ol, btm + b],
				[ol + ow / 4, t - b],
				[ol + (3 * ow) / 4, t - b],
				[ol + ow, btm + b],
			] as Pt[],
			inner: [
				[l, btm],
				[x2, t],
				[x4, t],
				[r, btm],
			] as Pt[],
			parts: [
				[[x2, t], c, [x4, t]],
				[[l, btm], c, [x2, t]],
				[[l, btm], [r, btm], c],
				[[r, btm], [x4, t], c],
			] as Pt[][],
		};
	}
	const [TL, TR, BR, BL]: Pt[] = [
		[l, t],
		[r, t],
		[r, btm],
		[l, btm],
	];
	return {
		outer: [
			[l - b, t - b],
			[r + b, t - b],
			[r + b, btm + b],
			[l - b, btm + b],
		] as Pt[],
		inner: [TL, TR, BR, BL],
		parts: [
			[TL, c, TR],
			[TL, BL, c],
			[BL, BR, c],
			[TR, c, BR],
		],
	};
}

const points = (pts: Pt[]) => pts.map((p) => p.join(",")).join(" ");

/** The pin's state bits as words, like the colour legend. */
function status(state: number) {
	if (state === 0) return m.pack_pin_done();
	const words: [number, () => string][] = [
		[1, m.pack_pin_reachable],
		[2, m.pack_pin_unreachable],
		[4, m.pack_pin_sequence_break],
		[8, m.pack_pin_inspect],
	];
	return words
		.filter(([bit]) => state & bit)
		.map(([, word]) => word())
		.join(", ");
}

function useNaturalSize(src: string) {
	const [size, setSize] = useState<Size | null>(null);
	useEffect(() => {
		const img = new Image();
		img.onload = () => setSize({ w: img.naturalWidth, h: img.naturalHeight });
		img.src = src;
		return () => {
			img.onload = null;
		};
	}, [src]);
	return size;
}

function useBoxSize() {
	const ref = useRef<HTMLDivElement>(null);
	const [size, setSize] = useState<Size | null>(null);
	useEffect(() => {
		const el = ref.current;
		if (!el) return;
		const ro = new ResizeObserver(([e]) =>
			setSize({ w: e.contentRect.width, h: e.contentRect.height }),
		);
		ro.observe(el);
		return () => ro.disconnect();
	}, []);
	return [ref, size] as const;
}

export type MapViewProps = {
	name: string;
	/** Where zoom and pan live, under this instance's `slot` in the layout. */
	store: MapStore;
	/** The last hint seq each map instance applied (`LayoutCtx.hinted`). */
	hinted: Map<string, number>;
	slot: string;
	ui: PackUi;
	state: PackState;
	img: (path: string) => string;
	/** Item clicks in the location popover. */
	click: (code: string, button: ItemButton) => void;
	/** Chest clicks in the location popover. */
	section: (location: string, index: number, button: SectionButton) => void;
};

export function MapView({
	name,
	store,
	hinted,
	slot,
	ui,
	state,
	img,
	click,
	section,
}: MapViewProps) {
	const map = ui.maps[name];
	const src = map ? img(map.img) : "";
	const natural = useNaturalSize(src);
	const [ref, box] = useBoxSize();
	const blur = useId();
	const help = useId();
	const id = store.key(name, slot);
	const z = useSyncExternalStore(
		(f) => store.subscribe(id, f),
		() => store.get(id),
	);
	// Hints since this instance last applied one, once its image size is known (`Pan` needs it).
	useLayoutEffect(() => {
		if (!natural) return;
		const key = `map:${id}`;
		const last = hinted.get(key) ?? 0;
		const old = store.get(id);
		let next = old;
		for (const h of state.hints)
			if (h.seq > last) next = mapHint(natural, next, name, id, h);
		hinted.set(key, Math.max(last, state.hints.at(-1)?.seq ?? 0));
		if (next !== old) store.set(id, next);
	}, [state.hints, hinted, natural, store, id, name]);
	const v =
		natural && box?.w && box.h ? view(natural, box, z.zoom, z.pan) : null;
	// The latest sizes for the native wheel listener.
	const sizes = useRef({ natural, box });
	sizes.current = { natural, box };
	// The press being dragged: where it started, and whether it moved past SLOP.
	const drag = useRef<{ x: number; y: number; z: Zoom; moved: boolean }>(null);
	// The pin whose popover is open, by its `pinIds` id.
	const [opened, setOpened] = useState<string | null>(null);
	const pinRefs = useRef<(SVGGElement | null)[]>([]);

	useEffect(() => {
		const el = ref.current;
		if (!el) return;
		// Native and non-passive, so the page doesn't scroll under the map.
		const wheel = (e: WheelEvent) => {
			const { natural: n, box: b } = sizes.current;
			if (!n || !b?.w || !b.h || !e.deltaY) return;
			e.preventDefault();
			const r = el.getBoundingClientRect();
			store.set(
				id,
				zoomAt(n, b, store.get(id), e.deltaY < 0, [
					e.clientX - r.left,
					e.clientY - r.top,
				]),
			);
		};
		el.addEventListener("wheel", wheel, { passive: false });
		return () => el.removeEventListener("wheel", wheel);
	}, [ref, store, id]);

	function down(e: PointerEvent) {
		if (e.button !== 0) return;
		drag.current = { x: e.clientX, y: e.clientY, z, moved: false };
	}
	function move(e: PointerEvent) {
		const d = drag.current;
		if (!d || !natural || !box) return;
		if (!(e.buttons & 1)) {
			drag.current = null;
			return;
		}
		const delta: [number, number] = [e.clientX - d.x, e.clientY - d.y];
		if (!d.moved && Math.hypot(...delta) <= SLOP) return;
		const next = dragPan(natural, box, d.z, delta);
		if (next === d.z) return;
		if (!d.moved) e.currentTarget.setPointerCapture(e.pointerId);
		d.moved = true;
		store.set(id, next);
	}
	function up() {
		// Cleared after the click that follows, which a drag swallows.
		setTimeout(() => {
			drag.current = null;
		});
	}
	function keys(e: KeyboardEvent) {
		if (!natural || !box) return;
		const c: [number, number] = [box.w / 2, box.h / 2];
		const step = Math.min(box.w, box.h) / 10;
		const pan: Record<string, [number, number]> = {
			ArrowLeft: [step, 0],
			ArrowRight: [-step, 0],
			ArrowUp: [0, step],
			ArrowDown: [0, -step],
		};
		let next: Zoom;
		if (e.key === "+" || e.key === "=") next = zoomAt(natural, box, z, true, c);
		else if (e.key === "-") next = zoomAt(natural, box, z, false, c);
		else if (e.key === "0") next = UNZOOMED;
		else if (pan[e.key]) next = dragPan(natural, box, z, pan[e.key]);
		else return;
		e.preventDefault();
		store.set(id, next);
	}
	const u = v && box ? v.w / box.w : 1;
	const ids = pinIds(ui.pins[name] ?? []);
	// `state.pins` is aligned with the UI of its `ui_rev`: none while the other UI is shown.
	const pins = (ui.rev === state.ui_rev ? (ui.pins[name] ?? []) : [])
		.map((pin, i) => {
			const [st, hl] = state.pins[name]?.[i] ?? [-1, 0];
			return { pin, i, id: ids[i], st, hl };
		})
		.filter(({ st }) => st !== -1);
	const key = (id: string) => (e: KeyboardEvent) => {
		if (e.key !== "Enter" && e.key !== " ") return;
		e.preventDefault();
		setOpened(id);
	};
	const close = (id: string) => {
		setOpened((o) => (o === id ? null : o));
		// Back to the pin, unless the click that closed it focused something else.
		const a = document.activeElement;
		if (
			!a ||
			a === document.body ||
			a === ref.current ||
			a.closest("[popover]")
		)
			pinRefs.current[ids.indexOf(id)]?.focus();
	};
	const openAt = opened === null ? -1 : ids.indexOf(opened);
	const openPin = ui.pins[name]?.[openAt];
	return (
		<>
			{/* biome-ignore lint/a11y/useSemanticElements: a fieldset is for form controls */}
			<div
				ref={ref}
				role="group"
				aria-label={name}
				aria-describedby={help}
				data-map={name}
				data-zoom={z.zoom}
				// biome-ignore lint/a11y/noNoninteractiveTabindex: the map takes keys to zoom and pan
				tabIndex={0}
				className="relative min-h-[200px] min-w-[200px] flex-1 overflow-hidden focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-sky-400"
				onKeyDown={keys}
				onPointerDown={down}
				onPointerMove={move}
				onPointerUp={up}
				onPointerCancel={up}
				onClickCapture={(e) => {
					if (drag.current?.moved) e.stopPropagation();
				}}
				// Middle click resets (mapwidget.cpp:205-210); no autoscroll on press.
				onMouseDown={(e) => e.button === 1 && e.preventDefault()}
				onAuxClick={(e) => {
					if (e.button === 1) store.set(id, UNZOOMED);
				}}
			>
				<p id={help} className="sr-only">
					{m.pack_map_help()}
				</p>
				{v && natural && (
					<svg
						className="absolute inset-0 size-full"
						viewBox={`${v.x} ${v.y} ${v.w} ${v.h}`}
					>
						<title>{name}</title>
						<filter id={blur} x="-2" y="-2" width="5" height="5">
							<feGaussianBlur stdDeviation={(GLOW * u) / 3} />
						</filter>
						<image
							href={src}
							width={natural.w}
							height={natural.h}
							style={{ imageRendering: ui.smooth.maps ? "auto" : "pixelated" }}
						/>
						{/* Pass 0: glows under every pin. */}
						{pins.map(({ pin, i, hl }) => {
							const c = HIGHLIGHT_COLORS[hl];
							if (!c) return null;
							return (
								<polygon
									key={i}
									data-glow={pin.location}
									points={points(pinGeometry(pin, v.base, u).inner)}
									fill={c}
									stroke={c}
									strokeWidth={2 * GLOW * u}
									strokeLinejoin="round"
									filter={`url(#${blur})`}
								/>
							);
						})}
						{pins.map(({ pin, i, id, st }) => {
							const g = pinGeometry(pin, v.base, u);
							const colors = pinColors(st);
							const uniform = colors.every((x) => x === colors[0]);
							return (
								// biome-ignore lint/a11y/useSemanticElements: an SVG pin can't be a <button>
								<g
									key={i}
									role="button"
									tabIndex={0}
									aria-label={m.pack_pin({
										location: ui.locations[pin.location]?.name ?? pin.location,
										status: status(st),
									})}
									data-pin={pin.location}
									className="group cursor-pointer outline-none"
									ref={(el) => {
										pinRefs.current[i] = el;
									}}
									onClick={() => setOpened(id)}
									onKeyDown={key(id)}
								>
									<polygon points={points(g.outer)} fill="#000" />
									{uniform ? (
										<polygon points={points(g.inner)} fill={colors[0]} />
									) : (
										g.parts.map((p, j) => (
											// biome-ignore lint/suspicious/noArrayIndexKey: fixed order
											<polygon key={j} points={points(p)} fill={colors[j]} />
										))
									)}
									<polygon
										points={points(g.outer)}
										fill="none"
										stroke="#fff"
										strokeWidth={2 * u}
										className="invisible group-focus-visible:visible"
									/>
								</g>
							);
						})}
					</svg>
				)}
			</div>
			{opened !== null && openPin && (
				<LocationPopover
					key={opened}
					id={openPin.location}
					ui={ui}
					state={state}
					img={img}
					click={click}
					section={section}
					anchor={() => pinRefs.current[openAt]?.getBoundingClientRect()}
					onClose={() => close(opened)}
				/>
			)}
		</>
	);
}
