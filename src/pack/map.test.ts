import { expect, test } from "vitest";
import { type Pin, pinIds } from "./map.tsx";

const pin = (location: string): Pin => ({
	location,
	x: 0,
	y: 0,
	size: 16,
	border: 1,
	shape: null,
});

test("pin ids follow the location, not the index, and number a location's repeats", () => {
	expect(pinIds([pin("a"), pin("b"), pin("a")])).toEqual(["a#0", "b#0", "a#1"]);
	// A new UI that inserts a pin before keeps the others' ids.
	expect(pinIds([pin("c"), pin("a"), pin("b"), pin("a")])).toEqual([
		"c#0",
		"a#0",
		"b#0",
		"a#1",
	]);
});
