// PopTracker 0.35.4 `MapWidget::calculateSrcAndDst` (ui/mapwidget.cpp:401-439, before its
// integer rounding and clipping, which an SVG viewBox doesn't need).

export type Size = { w: number; h: number };

/** The image rect shown in the viewport, as an SVG viewBox, and `base`: image px per screen px at
 * 1×, chosen so the whole image fits (letterboxed). Pan moves the image centre, in image px. */
export function view(
	img: Size,
	vp: Size,
	zoom = 1,
	pan: [number, number] = [0, 0],
) {
	const base = Math.max(img.w / vp.w, img.h / vp.h);
	const w = (base * vp.w) / zoom;
	const h = (base * vp.h) / zoom;
	return {
		x: img.w / 2 - pan[0] - w / 2,
		y: img.h / 2 - pan[1] - h / 2,
		w,
		h,
		base,
	};
}
export type View = ReturnType<typeof view>;

/** A map's zoom and pan (image px the centre moves by), as `MapWidget::_zoom`/`_panX`/`_panY`. */
export type Zoom = { zoom: number; pan: [number, number] };
export const UNZOOMED: Zoom = { zoom: 1, pan: [0, 0] };
type Pt = [number, number];

/** The image point under screen point `p` of the viewport. */
const under = (v: View, vp: Size, p: Pt): Pt => [
	v.x + (p[0] * v.w) / vp.w,
	v.y + (p[1] * v.h) / vp.h,
];

/** One wheel step at `cursor` (viewport px), `onScroll` in mapwidget.cpp:213-281: ×1.25 / ×0.8
 * keeping the image point under the cursor, clamped to [1, 1000] with < 1.01 snapping to 1;
 * scrolling out at 1× pulls the pan 30% of the viewport toward the centre. */
export function zoomAt(img: Size, vp: Size, s: Zoom, up: boolean, cursor: Pt) {
	const z = s.zoom * (up ? 1.25 : 0.8);
	const zoom = z < 1.01 ? 1 : Math.min(z, 1000);
	const old = view(img, vp, s.zoom, s.pan);
	// PopTracker's integer source rect stops at 1px.
	if (up && (old.w <= 1 || old.h <= 1)) return s;
	if (zoom !== s.zoom) {
		const [ox, oy] = under(old, vp, cursor);
		const [nx, ny] = under(view(img, vp, zoom, s.pan), vp, cursor);
		return { zoom, pan: [s.pan[0] + nx - ox, s.pan[1] + ny - oy] as Pt };
	}
	if (up || s.zoom !== 1) return s;
	const step = Math.min(vp.w, vp.h) * 0.3 * old.base;
	const dist = Math.hypot(...s.pan);
	if (dist <= step) return UNZOOMED;
	const k = (dist - step) / dist;
	return { zoom: 1, pan: [s.pan[0] * k, s.pan[1] * k] as Pt };
}

/** `start` dragged by `delta` screen px (mapwidget.cpp:128-156): only when zoomed or panned, and
 * at 1× the pan can reach 0 but not cross it. */
export function dragPan(img: Size, vp: Size, start: Zoom, delta: Pt): Zoom {
	const [px, py] = start.pan;
	if (start.zoom <= 1 && px === 0 && py === 0) return start;
	const scale = vp.w / view(img, vp, start.zoom, start.pan).w;
	const snap = (from: number, to: number) =>
		start.zoom <= 1 && ((from >= 0 && to < 0) || (from <= 0 && to > 0))
			? 0
			: to;
	return {
		zoom: start.zoom,
		pan: [snap(px, px + delta[0] / scale), snap(py, py + delta[1] / scale)],
	};
}

/** The image point at the viewport centre, and its inverse (mapwidget.cpp:519-531). */
export const getPanCenter = (img: Size, s: Zoom): Pt => [
	img.w / 2 - s.pan[0],
	img.h / 2 - s.pan[1],
];
export const setPanCenter = (img: Size, s: Zoom, c: Pt): Zoom => ({
	zoom: s.zoom,
	pan: [img.w / 2 - c[0], img.h / 2 - c[1]],
});

/** Zoom and pan per map instance on one Tracker tab, so they survive tab switches. Instances are
 * `name[n]` like trackerview.cpp's `numberedMapName`, numbered in mount order of their layout
 * slot. Task 22's hints `set` entries here; mounted maps follow through `subscribe`. */
export class MapStore {
	private slots = new Map<string, string>();
	private counts = new Map<string, number>();
	private views = new Map<string, Zoom>();
	private subs = new Map<string, Set<() => void>>();
	/** The instance key for map `name` at layout `slot`, stable once given. */
	key(name: string, slot: string) {
		const id = `${name}\0${slot}`;
		let k = this.slots.get(id);
		if (!k) {
			const n = this.counts.get(name) ?? 0;
			this.counts.set(name, n + 1);
			k = `${name}[${n}]`;
			this.slots.set(id, k);
		}
		return k;
	}
	/** Every instance key given so far. */
	keys() {
		return [...this.slots.values()];
	}
	get(key: string) {
		return this.views.get(key) ?? UNZOOMED;
	}
	set(key: string, z: Zoom) {
		this.views.set(key, z);
		for (const f of this.subs.get(key) ?? []) f();
	}
	subscribe(key: string, f: () => void) {
		const set = this.subs.get(key) ?? new Set();
		this.subs.set(key, set.add(f));
		return () => {
			set.delete(f);
		};
	}
}

/** `std::stof`'s leading number of `s` and the rest after it, or null when there is none. */
function stof(s: string): [number, string] | null {
	const m = /^\s*[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?/i.exec(s);
	return m ? [Number(m[0]), s.slice(m[0].length)] : null;
}

/** Map instance `key` (`name[n]`) of map `name` after `Tracker:UiHint` `h` (trackerview.cpp:936-960):
 * `reset`, `Zoom <map>` and `Pan <map>` (centre `x,y` in image px); other hints and unparsable
 * values leave `s` as it is. */
export function mapHint(
	img: Size,
	s: Zoom,
	name: string,
	key: string,
	h: { name: string; value: string },
): Zoom {
	if (h.name === "reset") return UNZOOMED;
	const target = (prefix: string) =>
		h.name.startsWith(prefix) &&
		(h.name.slice(prefix.length) === name ||
			h.name.slice(prefix.length) === key);
	if (target("Zoom ")) {
		const z = stof(h.value)?.[0];
		// ponytail: PopTracker takes any float; 0 or less would break the viewBox.
		return z !== undefined && z > 0 ? { zoom: z, pan: s.pan } : s;
	}
	if (target("Pan ")) {
		const x = stof(h.value);
		const y = x?.[1].startsWith(",") ? stof(x[1].slice(1)) : null;
		return x && y ? setPanCenter(img, s, [x[0], y[0]]) : s;
	}
	return s;
}
