import { expect, test } from "vitest";
import {
	color,
	hAlign,
	int,
	itemSize,
	margin,
	maxSize,
	type Spacing,
	size,
	spacing,
	vAlign,
} from "./style.ts";

const D: Spacing = [9, 9, 9, 9];

test("spacing parses every PopTracker margin form", () => {
	expect(spacing(3, D)).toEqual([3, 3, 3, 3]);
	expect(spacing(2.7, D)).toEqual([2, 2, 2, 2]);
	expect(spacing("4", D)).toEqual([4, 4, 4, 4]);
	// x,y: right takes left, bottom takes top.
	expect(spacing("4,2", D)).toEqual([4, 2, 4, 2]);
	expect(spacing("1,2,3", D)).toEqual([1, 2, 3, 2]);
	expect(spacing("1,2,3,4", D)).toEqual([1, 2, 3, 4]);
	expect(spacing("1, 2, 3, 4", D)).toEqual([1, 2, 3, 4]);
	expect(spacing("-1,0", D)).toEqual([-1, 0, -1, 0]);
	// Fractions are skipped to the next comma.
	expect(spacing("1.5,2.5", D)).toEqual([1, 2, 1, 2]);
	expect(spacing("1.5", D)).toEqual([1, 1, 1, 1]);
	// strtol base 0.
	expect(spacing("0x10,010", D)).toEqual([16, 8, 16, 8]);
	expect(spacing("abc", D)).toEqual([0, 0, 0, 0]);
	// Missing, empty or another type: the default.
	for (const v of [undefined, null, "", true, [1, 2]])
		expect(spacing(v, D)).toEqual(D);
});

test("margin defaults: 0 for items and inner arrays, 5 for the rest", () => {
	expect(margin("item", "dock", undefined)).toEqual([0, 0, 0, 0]);
	expect(margin("item", "dock", "2")).toEqual([2, 2, 2, 2]);
	expect(margin("array", "array", undefined)).toEqual([0, 0, 0, 0]);
	expect(margin("array", "group", undefined)).toEqual([0, 0, 0, 0]);
	expect(margin("array", "dock", undefined)).toEqual([5, 5, 5, 5]);
	expect(margin("array", "container", "4,4")).toEqual([4, 4, 4, 4]);
	expect(margin("canvas", "array", undefined)).toEqual([5, 5, 5, 5]);
	expect(margin("itemgrid", "array", undefined)).toEqual([5, 5, 5, 5]);
	// PopTracker sets no margin on the other containers.
	for (const t of ["dock", "group", "tabbed", "container", "map"])
		expect(margin(t, "dock", "8")).toBeNull();
});

test("colours: RGB, ARGB, RRGGBB and AARRGGBB", () => {
	expect(color("#202020")).toBe("rgba(32, 32, 32, 1)");
	expect(color("202020")).toBe("rgba(32, 32, 32, 1)");
	expect(color("#4a000000")).toBe("rgba(0, 0, 0, 0.29)");
	expect(color("#80FF0000")).toBe("rgba(255, 0, 0, 0.502)");
	expect(color("#f00")).toBe("rgba(255, 0, 0, 1)");
	expect(color("#8f00")).toBe("rgba(255, 0, 0, 0.533)");
	// Another length is transparent; none at all is no background.
	expect(color("#12345")).toBe("rgba(0, 0, 0, 0)");
	expect(color("")).toBeNull();
	expect(color(undefined)).toBeNull();
	expect(color(42)).toBeNull();
});

test("alignments", () => {
	expect(
		["left", "center", "right", "stretch", "", undefined].map((v) => hAlign(v)),
	).toEqual(["start", "center", "end", "start", "start", "start"]);
	expect(hAlign("bogus", "end")).toBe("end");
	expect(
		["top", "center", "middle", "bottom", "stretch", undefined].map((v) =>
			vAlign(v),
		),
	).toEqual(["start", "center", "center", "end", "start", "start"]);
	expect(vAlign(undefined, "center")).toBe("center");
});

test("max sizes and integers", () => {
	expect(maxSize({ max_width: 200, max_height: "120" })).toEqual({
		maxWidth: 200,
		maxHeight: 120,
	});
	expect(maxSize({ max_width: -1, max_height: 0 })).toEqual({});
	expect(maxSize({ max_width: 1.5, max_height: "12px" })).toEqual({});
	expect(int(" 7", 0)).toBe(7);
	expect(int(null, 3)).toBe(3);
});

test("item sizes follow to_size and to_pixel", () => {
	expect(size("2,3", [9, 9])).toEqual([2, 3]);
	expect(size(" 48, 40", [9, 9])).toEqual([48, 40]);
	expect(size("1.5,7", [9, 9])).toEqual([1, 7]);
	expect(size(true, [9, 9])).toEqual([9, 9]);
	expect(itemSize({})).toEqual([-1, -1]);
	expect(itemSize({ item_size: 3 })).toEqual([32, 32]);
	expect(itemSize({ item_size: "4,7" })).toEqual([48, 128]);
	expect(itemSize({ item_size: 40, item_height: 20 })).toEqual([40, 20]);
	expect(itemSize({ item_width: 3 })).toEqual([3, -1]);
});
