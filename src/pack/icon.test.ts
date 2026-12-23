import { expect, test } from "vitest";
import { parseIcon } from "./icon.ts";

const GREY = "grayscale(1) brightness(0.667)";

test("the path ends at the first colon, with no mods without one", () => {
	expect(parseIcon("images/a.png")).toEqual({
		layers: [{ path: "images/a.png", filter: "" }],
		unknown: [],
	});
	expect(parseIcon("images/a.png:dim:x").layers[0].path).toBe("images/a.png");
	expect(parseIcon("images/a.png:dim:x").unknown).toEqual(["dim:x"]);
});

test("@disabled, @disable and grey are PopTracker's grey filter by default", () => {
	for (const mod of ["@disabled", "@disable", "grey", "gray", "disable"])
		expect(parseIcon(`a.png:${mod}`).layers[0].filter).toBe(GREY);
	expect(parseIcon("a.png:brightness|0.25,saturation|2").layers[0].filter).toBe(
		"brightness(0.25) saturate(2)",
	);
	expect(parseIcon("a.png:dim,greyscale").layers[0].filter).toBe(
		"brightness(0.5) grayscale(1)",
	);
});

test("@disabled follows the pack's disabled_image_filter, in overlays too", () => {
	// Celeste 2.1.3's settings.json value.
	const celeste = "greyscale, dim";
	expect(parseIcon("a.png:@disabled", celeste).layers[0].filter).toBe(
		"grayscale(1) brightness(0.5)",
	);
	expect(
		parseIcon("a.png:overlay|b.png|@disable", celeste).layers[1].filter,
	).toBe("grayscale(1) brightness(0.5)");
	expect(parseIcon("a.png:@disabled", "brightness|0.3,").layers[0].filter).toBe(
		"brightness(0.3)",
	);
	// Not expanded again inside the list.
	expect(parseIcon("a.png:@disabled", "@disabled").unknown).toEqual([
		"@disabled",
	]);
});

test("an overlay stacks with its own mods, and later mods cover it too", () => {
	expect(parseIcon("a.png:@disabled,overlay|b.png|dim").layers).toEqual([
		{ path: "a.png", filter: GREY },
		{ path: "b.png", filter: "brightness(0.5)" },
	]);
	expect(parseIcon("a.png:overlay|b.png,@disabled").layers).toEqual([
		{ path: "a.png", filter: GREY },
		{ path: "b.png", filter: GREY },
	]);
});

test("none does nothing, and unknown mods are listed", () => {
	expect(parseIcon("a.png:none")).toEqual({
		layers: [{ path: "a.png", filter: "" }],
		unknown: [],
	});
	expect(parseIcon("a.png:sparkle,overlay|b.png|glow")).toEqual({
		layers: [
			{ path: "a.png", filter: "" },
			{ path: "b.png", filter: "" },
		],
		unknown: ["sparkle", "glow"],
	});
});
