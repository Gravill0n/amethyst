// A PopTracker 0.35.4 map widget (ui/mapwidget.cpp `MapWidget::render`, :287-392): the map image
// fitted in its box, glows first, then each visible pin in its shape and state colours.
import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import type { PackState, PackUi } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { HIGHLIGHT_COLORS, pinColors } from "./colors.ts";
import { type Size, view } from "./mapview.ts";

export type Pin = PackUi["pins"][string][number];
type Pt = [number, number];

/** `drawRectGlow` & co. reach this many screen px past the pin. */
const GLOW = 10;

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
	ui: PackUi;
	state: PackState;
	img: (path: string) => string;
	/** Task 20 hooks the location popover here. */
	open?: (pin: Pin) => void;
};

export function MapView({ name, ui, state, img, open }: MapViewProps) {
	const map = ui.maps[name];
	const src = map ? img(map.img) : "";
	const natural = useNaturalSize(src);
	const [ref, box] = useBoxSize();
	const blur = useId();
	// Zoom and pan (Task 19) pass through `view` here.
	const v = natural && box?.w && box.h ? view(natural, box) : null;
	const u = v && box ? v.w / box.w : 1;
	const pins = (ui.pins[name] ?? [])
		.map((pin, i) => {
			const [st, hl] = state.pins[name]?.[i] ?? [-1, 0];
			return { pin, i, st, hl };
		})
		.filter(({ st }) => st !== -1);
	const key = (pin: Pin) => (e: KeyboardEvent) => {
		if (e.key !== "Enter" && e.key !== " ") return;
		e.preventDefault();
		open?.(pin);
	};
	return (
		// biome-ignore lint/a11y/useSemanticElements: a fieldset is for form controls
		<div
			ref={ref}
			role="group"
			aria-label={name}
			data-map={name}
			className="relative min-h-[200px] min-w-[200px] flex-1 overflow-hidden"
		>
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
					{pins.map(({ pin, i, st }) => {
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
								onClick={() => open?.(pin)}
								onKeyDown={key(pin)}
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
	);
}
