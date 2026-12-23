import { expect, test } from "vitest";
import {
	HIGHLIGHT_COLORS,
	pinColors,
	STATE_COLORS,
	sectionColor,
	TRIANGLE_VALUES,
} from "./colors.ts";

test("the 17 state colours are PopTracker 0.35.4's", () => {
	expect(STATE_COLORS).toEqual([
		"#3f3f3f",
		"#20ff20",
		"#cf1010",
		"#ff9f20",
		"#ffff20",
		"#afff20",
		"#ef5500",
		"#ff9f20",
		"#3040ff",
		"#20ffff",
		"#c010ff",
		"#ff9f20",
		"#20d0d0",
		"#ff9f20",
		"#20d0d0",
		"#ff9f20",
		"#000000",
	]);
});

test("the 16 triangle rows are PopTracker 0.35.4's", () => {
	expect(TRIANGLE_VALUES).toEqual([
		[0, 0, 0, 0],
		[1, 1, 1, 1],
		[2, 2, 2, 2],
		[2, 2, 1, 1],
		[4, 4, 4, 4],
		[4, 4, 1, 1],
		[2, 2, 4, 4],
		[4, 2, 1, 1],
		[8, 8, 8, 8],
		[8, 8, 1, 1],
		[2, 2, 8, 8],
		[8, 2, 1, 1],
		[4, 4, 8, 8],
		[4, 8, 1, 1],
		[4, 2, 8, 8],
		[4, 2, 1, 8],
	]);
});

test("highlight glows by Highlight value, none for NONE", () => {
	expect(HIGHLIGHT_COLORS).toEqual({
		[-1]: "rgba(255, 0, 0, 0.8)",
		1: "rgba(106, 127, 248, 0.8)",
		2: "rgba(255, 255, 255, 0.733)",
		3: "rgba(255, 215, 0, 0.8)",
	});
});

test("pins split per triangle row; out of range is the error colour", () => {
	expect(pinColors(3)).toEqual(["#cf1010", "#cf1010", "#20ff20", "#20ff20"]);
	expect(pinColors(1)).toEqual(Array(4).fill("#20ff20"));
	expect(pinColors(16)).toEqual(Array(4).fill("#000000"));
});

test("section colours are maptooltip.cpp's StateColors mixed 18/255 towards white", () => {
	const mix = (rgb: number[]) =>
		`#${rgb
			.map((v) =>
				Math.floor((0xff * 18 + v * 237) / 255)
					.toString(16)
					.padStart(2, "0"),
			)
			.join("")}`;
	expect(sectionColor(6)).toBe(mix([0xff, 0xff, 0xff]));
	expect(sectionColor(1)).toBe(mix([0xff, 0xff, 0xff]));
	expect(sectionColor(7)).toBe(mix([0xff, 0xff, 0xff]));
	expect(sectionColor(0)).toBe(mix([0xcf, 0x10, 0x10]));
	expect(sectionColor(5)).toBe(mix([0xff, 0xff, 0x20]));
	expect(sectionColor(3)).toBe(mix([0x30, 0x40, 0xff]));
});
