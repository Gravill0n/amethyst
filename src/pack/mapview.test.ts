import { expect, test, vi } from "vitest";
import {
	dragPan,
	getPanCenter,
	MapStore,
	mapHint,
	setPanCenter,
	UNZOOMED,
	view,
	type Zoom,
	zoomAt,
} from "./mapview.ts";

const img = { w: 800, h: 600 };
const vp = { w: 400, h: 400 };
/** The image point under screen point `p`. */
const under = (s: Zoom, p: [number, number]) => {
	const v = view(img, vp, s.zoom, s.pan);
	return [v.x + (p[0] * v.w) / vp.w, v.y + (p[1] * v.h) / vp.h];
};

test("zooming keeps the image point under the cursor", () => {
	let s = UNZOOMED;
	const cursor: [number, number] = [300, 120];
	const at = under(s, cursor);
	for (let i = 0; i < 3; i++) s = zoomAt(img, vp, s, true, cursor);
	expect(s.zoom).toBeCloseTo(1.25 ** 3);
	const now = under(s, cursor);
	expect(now[0]).toBeCloseTo(at[0]);
	expect(now[1]).toBeCloseTo(at[1]);
	s = zoomAt(img, vp, s, false, cursor);
	expect(s.zoom).toBeCloseTo(1.25 ** 2);
	expect(under(s, cursor)[0]).toBeCloseTo(at[0]);
});

test("zoom clamps to [1, 1000], snaps below 1.01, and stops at a 1px source", () => {
	expect(zoomAt(img, vp, UNZOOMED, false, [0, 0])).toEqual(UNZOOMED);
	// 1.25 × 0.8 = 1 exactly; 1.26 × 0.8 = 1.008 snaps to 1.
	expect(
		zoomAt(img, vp, { zoom: 1.26, pan: [0, 0] }, false, [200, 200]).zoom,
	).toBe(1);
	const big = { w: 8000, h: 6000 };
	expect(
		zoomAt(big, vp, { zoom: 900, pan: [0, 0] }, true, [200, 200]).zoom,
	).toBe(1000);
	// 800 / 400 × 400 / 1000 = 0.8 px of source: no further zoom.
	const tiny = { zoom: 1000, pan: [3, 4] as [number, number] };
	expect(zoomAt(img, vp, tiny, true, [10, 10])).toBe(tiny);
});

test("scrolling out at 1× pulls the pan back toward the centre", () => {
	// step = min(400, 400) × 0.3 × base 2 = 240 image px.
	const s = zoomAt(img, vp, { zoom: 1, pan: [300, 400] }, false, [0, 0]);
	expect(s.zoom).toBe(1);
	expect(Math.hypot(...s.pan)).toBeCloseTo(500 - 240);
	expect(s.pan[0] / s.pan[1]).toBeCloseTo(0.75);
	const t = zoomAt(img, vp, s, false, [0, 0]);
	expect(Math.hypot(...t.pan)).toBeCloseTo(20);
	expect(zoomAt(img, vp, t, false, [0, 0])).toBe(UNZOOMED);
});

test("drag pans when zoomed or panned, and snaps at 0 at 1×", () => {
	expect(dragPan(img, vp, UNZOOMED, [50, 30])).toBe(UNZOOMED);
	// At zoom 2 a screen px is 1 image px.
	expect(dragPan(img, vp, { zoom: 2, pan: [0, 0] }, [50, -30]).pan).toEqual([
		50, -30,
	]);
	// Panned at 1×: may move back to 0 but not past it.
	const s = dragPan(img, vp, { zoom: 1, pan: [40, -10] }, [-100, 2]);
	expect(s.pan).toEqual([0, -6]);
});

test("pan centre round-trips", () => {
	const s = setPanCenter(img, { zoom: 3, pan: [0, 0] }, [100, 250]);
	expect(s.pan).toEqual([300, 50]);
	expect(getPanCenter(img, s)).toEqual([100, 250]);
	expect(getPanCenter(img, UNZOOMED)).toEqual([400, 300]);
});

test("the store numbers instances in mount order, keeps them, and notifies", () => {
	const store = new MapStore();
	expect(store.key("ow", "/0/0")).toBe("ow[0]");
	expect(store.key("cave", "/1/0")).toBe("cave[0]");
	expect(store.key("ow", "/2/0")).toBe("ow[1]");
	expect(store.key("ow", "/0/0")).toBe("ow[0]");
	const hit = vi.fn();
	const off = store.subscribe("ow[1]", hit);
	expect(store.get("ow[1]")).toBe(UNZOOMED);
	store.set("ow[1]", { zoom: 2, pan: [1, 1] });
	expect(hit).toHaveBeenCalledTimes(1);
	expect(store.get("ow[1]").zoom).toBe(2);
	off();
	store.set("ow[1]", UNZOOMED);
	expect(hit).toHaveBeenCalledTimes(1);
});

test("hints zoom, pan and reset the named map or its numbered instance", () => {
	const hint = (s: Zoom, key: string, name: string, value = "") =>
		mapHint(img, s, "overworld", key, { name, value });
	const z2 = hint(UNZOOMED, "overworld[0]", "Zoom overworld", "2");
	expect(z2).toEqual({ zoom: 2, pan: [0, 0] });
	expect(hint(UNZOOMED, "overworld[0]", "Zoom overworld", " 1.5x")).toEqual({
		zoom: 1.5,
		pan: [0, 0],
	});
	const panned = hint(z2, "overworld[0]", "Pan overworld", "100,150");
	expect(getPanCenter(img, panned)).toEqual([100, 150]);
	expect(panned.zoom).toBe(2);
	// Indexed names reach that instance only.
	expect(hint(UNZOOMED, "overworld[0]", "Zoom overworld[1]", "2")).toBe(
		UNZOOMED,
	);
	expect(hint(UNZOOMED, "overworld[1]", "Zoom overworld[1]", "2").zoom).toBe(2);
	// Other maps, other hints and values that aren't numbers change nothing.
	for (const [name, value] of [
		["Zoom cave", "2"],
		["Zoom overworld", "big"],
		["Zoom overworld", "0"],
		["Pan overworld", "100"],
		["Pan overworld", "100;100"],
		["Pan overworld", "100,y"],
		["ActivateTab", "Cave"],
		["Zoomoverworld", "2"],
	])
		expect(hint(z2, "overworld[0]", name, value)).toBe(z2);
	expect(hint(panned, "overworld[0]", "reset")).toBe(UNZOOMED);
});
