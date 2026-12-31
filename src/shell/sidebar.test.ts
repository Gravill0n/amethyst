import { expect, test } from "vitest";
import { shortNames } from "./Sidebar.tsx";

test("drops the beginning that all your games share, up to a separator", () => {
	expect(shortNames(["Gravi_Emerald", "Gravi_Zelda"])).toEqual([
		"Emerald",
		"Zelda",
	]);
	expect(shortNames(["Al-Sky", "Al-Sun"])).toEqual(["Sky", "Sun"]);
	expect(shortNames(["Al B_Sky", "Al B_Sun", "Al C"])).toEqual([
		"B_Sky",
		"B_Sun",
		"C",
	]);
	// Shared letters without a separator are part of the name.
	expect(shortNames(["Emerald", "Emil"])).toEqual(["Emerald", "Emil"]);
	expect(shortNames(["Gravi_Sky", "Ash"])).toEqual(["Gravi_S", "Ash"]);
});

test("never leaves a name empty", () => {
	expect(shortNames(["Gravi_", "Gravi_Zelda"])).toEqual(["Gravi_", "Gravi_Z"]);
	expect(shortNames(["Gravi", "Gravi_Zelda"])).toEqual(["Gravi", "Gravi_Z"]);
	expect(shortNames([])).toEqual([]);
});

test("one game loses its own beginning too", () => {
	expect(shortNames(["Gravi_Emerald"])).toEqual(["Emerald"]);
	expect(shortNames(["Ash"])).toEqual(["Ash"]);
});

test("names cut to the same letters show their first 4 and last 2", () => {
	expect(shortNames(["G_Platinum1", "G_Platinum2", "G_Diamond12"])).toEqual([
		"Plat…m1",
		"Plat…m2",
		"Diamond",
	]);
	// Counted in characters, not UTF-16 units.
	expect(shortNames(["😀😀😀😀😀😀😀😀", "Ash"])).toEqual([
		"😀😀😀😀😀😀😀",
		"Ash",
	]);
});
