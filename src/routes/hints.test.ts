import { expect, test } from "vitest";
import type { HintRow, SlotRow } from "../ipc.ts";
import {
	type HintsSearch,
	hintStatusLabel,
	hintTables,
	validateHintsSearch,
} from "./hints.tsx";
import { hintBlock, suggest } from "./request-hint.tsx";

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

test("status label: Found, else the hint status", () => {
	expect(
		[0, 10, 20, 30, 99].map((status) =>
			hintStatusLabel(hint("A", "X", { status })),
		),
	).toEqual(["Not set", "No priority", "Avoid", "Priority", "Not set"]);
	expect(hintStatusLabel(hint("A", "X", { found: true, status: 30 }))).toBe(
		"Found",
	);
});

test("hints search keeps known values; the rest, and the old `dir`, are undefined so that the router drops them", () => {
	expect(validateHintsSearch({ slot: "A", state: "all" })).toStrictEqual({
		slot: "A",
		state: "all",
		dir: undefined,
	});
	const none = { slot: undefined, state: undefined, dir: undefined };
	expect(
		validateHintsSearch({ slot: "", dir: "against", state: "bogus" }),
	).toStrictEqual(none);
	expect(validateHintsSearch({ slot: 3, state: "unfound" })).toStrictEqual(
		none,
	);
	expect(validateHintsSearch({})).toStrictEqual(none);
});

const rows = [
	hint("A", "X", { item: "1" }),
	hint("X", "B", { item: "2" }),
	hint("A", "B", { item: "3" }),
	hint("B", "Y", { item: "4", found: true }),
	hint("X", "A", { item: "5", found: true }),
];
/** The items of each table, for your games A and B. */
const tables = (search: HintsSearch) => {
	const { need, others } = hintTables(rows, ["A", "B"], search);
	return [need, others].map((hs) => hs.map((h) => h.item).join(""));
};

test("each hint is in one table; one between two of your games is under what you need", () => {
	expect(tables({ state: "all" })).toEqual(["134", "25"]);
	expect(tables({})).toEqual(["13", "2"]);
	expect(tables({ state: "found" })).toEqual(["4", "5"]);
});

test("with a game picked, the tables are relative to it", () => {
	expect(tables({ slot: "A", state: "all" })).toEqual(["13", "5"]);
	// B holds 3, which A needs.
	expect(tables({ slot: "B", state: "all" })).toEqual(["4", "23"]);
	expect(tables({ slot: "B", state: "found" })).toEqual(["4", ""]);
	// Not one of your games: no game filter.
	expect(tables({ slot: "X" })).toEqual(tables({}));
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
	lock: null,
	stuck: false,
	revision: 0,
	...rest,
});

test("suggestions: names with what is typed, those that start with it first, 8 at most", () => {
	const names = ["Old Rod", "Pokéblock", "Rod Case", "Super Rod", "Surf"];
	expect(suggest(names, " rod")).toEqual(["Rod Case", "Old Rod", "Super Rod"]);
	expect(suggest(names, "poke")).toEqual(["Pokéblock"]);
	// Nothing to suggest: no text yet, no match, or the name is whole.
	for (const typed of ["", " ", "bow", "Surf"])
		expect(suggest(names, typed)).toEqual([]);
	const many = Array.from({ length: 5000 }, (_, i) => `Route ${i}`);
	expect(suggest(many, "route")).toEqual(many.slice(0, 8));
	expect(suggest(many, "ute")).toEqual(many.slice(0, 8));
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
