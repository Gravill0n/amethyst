import { expect, test } from "vitest";
import type { HintRow, SlotRow } from "../ipc.ts";
import {
	filterHints,
	hintMarks,
	hintStatusLabel,
	validateHintsSearch,
} from "./hints.tsx";
import { hintBlock } from "./request-hint.tsx";

const hint = (receiving: string, finding: string, rest = {}): HintRow => ({
	receiving,
	finding,
	item: "Surf",
	location: "Route 110 - Item 1",
	entrance: "",
	found: false,
	status: 0,
	item_flags: 1,
	...rest,
});

test("marks your slots as receiver (for you) or finder (against you)", () => {
	const mine = new Set(["A", "B"]);
	expect(hintMarks(hint("A", "X"), mine)).toEqual({
		forYou: true,
		againstYou: false,
	});
	expect(hintMarks(hint("X", "B"), mine)).toEqual({
		forYou: false,
		againstYou: true,
	});
	// A hint between two of your slots is both.
	expect(hintMarks(hint("A", "B"), mine)).toEqual({
		forYou: true,
		againstYou: true,
	});
});

test("status label: Found, else Not found and the hint status", () => {
	expect(
		[0, 10, 20, 30, 40, 99].map((status) =>
			hintStatusLabel(hint("A", "X", { status })),
		),
	).toEqual([
		"Not found · Unspecified",
		"Not found · No priority",
		"Not found · Avoid",
		"Not found · Priority",
		"Found",
		"Not found · Unspecified",
	]);
	expect(hintStatusLabel(hint("A", "X", { found: true, status: 0 }))).toBe(
		"Found",
	);
});

test("hints search keeps known values and drops the rest", () => {
	expect(
		validateHintsSearch({ slot: "A", dir: "against", state: "all" }),
	).toEqual({ slot: "A", dir: "against", state: "all" });
	expect(validateHintsSearch({ dir: "for", state: "found" })).toEqual({
		dir: "for",
		state: "found",
	});
	expect(
		validateHintsSearch({ slot: "", dir: "sideways", state: "bogus" }),
	).toEqual({});
	expect(validateHintsSearch({ slot: 3, state: "unfound" })).toEqual({});
	expect(validateHintsSearch({})).toEqual({});
});

const rows = [
	hint("A", "X", { item: "1" }),
	hint("X", "B", { item: "2" }),
	hint("A", "B", { item: "3" }),
	hint("B", "Y", { item: "4", found: true }),
	hint("X", "A", { item: "5", status: 40 }),
];
const items = (hs: HintRow[]) => hs.map((h) => h.item);
const mine = new Set(["A", "B"]);

test("filterHints defaults to unfound hints", () => {
	expect(items(filterHints(rows, mine, {}))).toEqual(["1", "2", "3"]);
	expect(items(filterHints(rows, mine, { state: "found" }))).toEqual([
		"4",
		"5",
	]);
	expect(items(filterHints(rows, mine, { state: "all" }))).toHaveLength(5);
});

test("filterHints by slot matches its receiver or finder", () => {
	expect(items(filterHints(rows, mine, { slot: "B", state: "all" }))).toEqual([
		"2",
		"3",
		"4",
	]);
	// Not one of your slots: no slot filter.
	expect(
		items(filterHints(rows, mine, { slot: "X", state: "all" })),
	).toHaveLength(5);
});

test("filterHints by direction; own-to-own hints match both", () => {
	expect(items(filterHints(rows, mine, { dir: "for", state: "all" }))).toEqual([
		"1",
		"3",
		"4",
	]);
	expect(
		items(filterHints(rows, mine, { dir: "against", state: "all" })),
	).toEqual(["2", "3", "5"]);
});

test("with a slot picked, direction is relative to that slot", () => {
	// B receives 4 and finds 2 and 3 (3 is A<-B, own-to-own: only against B).
	expect(
		items(filterHints(rows, mine, { slot: "B", dir: "for", state: "all" })),
	).toEqual(["4"]);
	expect(
		items(filterHints(rows, mine, { slot: "B", dir: "against", state: "all" })),
	).toEqual(["2", "3"]);
});

test("filterHints combines the three filters", () => {
	expect(items(filterHints(rows, mine, { slot: "A", dir: "against" }))).toEqual(
		[],
	);
	expect(
		items(filterHints(rows, mine, { slot: "A", dir: "against", state: "all" })),
	).toEqual(["5"]);
	expect(
		items(filterHints(rows, mine, { slot: "A", dir: "for", state: "found" })),
	).toEqual([]);
});

const slotRow = (rest: Partial<SlotRow> = {}): SlotRow => ({
	name: "A",
	game: "Pokemon Emerald",
	mine: true,
	state: { kind: "Connected" },
	checked: 0,
	total: 10,
	goal_status: null,
	last_sent: null,
	last_item: null,
	logic: null,
	hint_points: 12,
	hint_cost: 5,
	stuck: false,
	...rest,
});

test("hintBlock: Send needs your connected slot, enough points and an exact name", () => {
	const items = ["Surf", "Mach Bike"];
	expect(hintBlock(slotRow(), items, "Surf")).toBeNull();
	// Exact entries only: no partial, case-folded or padded names.
	for (const target of ["", "Su", "surf", " Surf"])
		expect(hintBlock(slotRow(), items, target)).toBe("UnknownName");
	// Names not loaded yet.
	expect(hintBlock(slotRow(), undefined, "Surf")).toBe("UnknownName");
	expect(hintBlock(undefined, items, "Surf")).toBe("UnknownSlot");
	expect(hintBlock(slotRow({ mine: false }), items, "Surf")).toBe(
		"UnknownSlot",
	);
	expect(
		hintBlock(
			slotRow({
				state: { kind: "Reconnecting", detail: { attempt: 1, retry_at: 0 } },
			}),
			items,
			"Surf",
		),
	).toBe("NotConnected");
	// Points equal to the cost are enough; fewer block before any name is typed.
	expect(hintBlock(slotRow({ hint_points: 5 }), items, "Surf")).toBeNull();
	expect(hintBlock(slotRow({ hint_points: 2, hint_cost: 6 }), items, "")).toBe(
		"NotEnoughPoints",
	);
});

test("hintBlock: a location hint needs an exact name from the slot's locations", () => {
	const locations = ["Route 110 - Item 1", "Route 104 - Item 2"];
	expect(hintBlock(slotRow(), locations, "Route 110 - Item 1")).toBeNull();
	// An item name is not a location.
	for (const target of ["Route 1", "Surf", "route 110 - item 1"])
		expect(hintBlock(slotRow(), locations, target)).toBe("UnknownName");
	expect(
		hintBlock(
			slotRow({ hint_points: 2, hint_cost: 6 }),
			locations,
			"Route 110 - Item 1",
		),
	).toBe("NotEnoughPoints");
	expect(
		hintBlock(
			slotRow({ state: { kind: "Connecting" } }),
			locations,
			"Route 110 - Item 1",
		),
	).toBe("NotConnected");
});
