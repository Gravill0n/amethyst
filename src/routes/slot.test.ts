import { expect, test } from "vitest";
import type { HintRow, SlotDetail } from "../ipc.ts";
import {
	groupChecks,
	neededHere,
	type View,
	validateSlotSearch,
} from "./slot-checks.tsx";
import { shownItems } from "./slot-items.tsx";

type Check = SlotDetail["missing"][number];
let id = 0;
const check = (
	name: string,
	region: string | null,
	in_logic: boolean | null = false,
): Check => ({ id: ++id, name, region, in_logic });

/** Each group as [region, in logic, left, names of the checks that the view and the filter keep]. */
const summary = (missing: Check[], filter = "", view: View = "left") =>
	groupChecks({ missing, done: [] }, view, filter).map((g) => [
		g.region,
		g.inLogic,
		g.left,
		g.checks.map((c) => c.name),
	]);

test("groups by region in natural order, checks without a region last", () => {
	expect(
		summary([
			check("Ball", "Route 110", true),
			check("Berry", null, true),
			check("Coin", "Route 9"),
			check("Fossil", "Route 110"),
			check("Gem", ""),
			check("Orb", "cave", true),
		]),
	).toEqual([
		["cave", 1, 1, ["Orb"]],
		["Route 9", 0, 1, ["Coin"]],
		["Route 110", 1, 2, ["Ball", "Fossil"]],
		[null, 1, 2, ["Berry", "Gem"]],
	]);
});

test("counts add up to the slot's totals", () => {
	const missing = Array.from({ length: 50 }, (_, i) =>
		check(`Item ${i}`, i % 7 ? `Region ${i % 7}` : null, i % 3 === 0),
	);
	const groups = groupChecks({ missing, done: [] }, "left", "");
	expect(groups.reduce((n, g) => n + g.left, 0)).toBe(50);
	expect(groups.reduce((n, g) => n + g.inLogic, 0)).toBe(
		missing.filter((c) => c.in_logic).length,
	);
});

test("without regions, everything is in one group that has none", () => {
	expect(
		summary([check("Ball", null, null), check("Coin", null, null)]),
	).toEqual([[null, 0, 2, ["Ball", "Coin"]]]);
	expect(summary([])).toEqual([]);
});

test("the filter ignores case, accents and outer spaces, and keeps the counts", () => {
	const missing = [
		check("Poké Ball", "Route 1", true),
		check("Potion", "Route 1", true),
		check("Potion", null),
	];
	const kept = [
		["Route 1", 2, 2, ["Poké Ball"]],
		[null, 0, 1, []],
	];
	expect(summary(missing, "  POKE ")).toEqual(kept);
	// Typed with a combining accent.
	expect(summary(missing, "poke\u0301")).toEqual(kept);
	expect(summary(missing, "   ")).toEqual(summary(missing));
});

test("a filter that matches a region keeps all of its checks", () => {
	expect(
		summary(
			[
				check("Ball", "Forêt"),
				check("Coin", "Forêt"),
				check("Foret key", "Cave"),
				check("Gem", "Cave"),
			],
			"foret",
		),
	).toEqual([
		["Cave", 0, 2, ["Foret key"]],
		["Forêt", 0, 2, ["Ball", "Coin"]],
	]);
});

test("a filter that matches nothing keeps no check", () => {
	expect(
		summary([check("Ball", "Cave"), check("Coin", null)], "zzz").flatMap(
			([, , , names]) => names,
		),
	).toEqual([]);
});

test("each view keeps its own checks, and every count stays the whole region's", () => {
	const slot = {
		missing: [
			check("Ball", "Cave", true),
			check("Coin", "Cave"),
			check("Gem", "Lake"),
		],
		done: [check("Orb", "Cave"), check("Shell", "Beach")],
	};
	const names = (view: View, filter = "") =>
		groupChecks(slot, view, filter).map((g) => [
			g.region,
			g.done,
			g.inLogic,
			g.left,
			g.checks.map((c) => c.name),
		]);
	expect(names("in_logic")).toEqual([
		["Beach", 1, 0, 0, []],
		["Cave", 1, 1, 2, ["Ball"]],
		["Lake", 0, 0, 1, []],
	]);
	expect(names("left")).toEqual([
		["Beach", 1, 0, 0, []],
		["Cave", 1, 1, 2, ["Ball", "Coin"]],
		["Lake", 0, 0, 1, ["Gem"]],
	]);
	expect(names("done", "cave")).toEqual([
		["Beach", 1, 0, 0, []],
		["Cave", 1, 1, 2, ["Orb"]],
		["Lake", 0, 0, 1, []],
	]);
});

test("a check's hint: by its place in this slot's world, until the item is found", () => {
	const hint = (finding: string, location: string, found = false): HintRow => ({
		receiving: "Misty",
		finding,
		item: `from ${finding}`,
		location,
		entrance: "",
		found,
		status: found ? 40 : 0,
		item_flags: 1,
	});
	const needed = neededHere(
		[
			hint("Ash", "Cave - Item 1"),
			hint("Gary", "Cave - Item 1"),
			hint("Ash", "Cave - Item 2", true),
			hint("Gary", "Cave - Item 3"),
		],
		"Ash",
	);
	expect([...needed.keys()]).toEqual(["Cave - Item 1"]);
	expect(needed.get("Cave - Item 1")?.item).toBe("from Ash");
});

test("the address keeps only what the page knows", () => {
	const all = {
		tab: "items",
		view: "done",
		filter: "Cave",
		item: "Potion",
		kind: "trap",
		state: "found",
		hint: "Surf",
	};
	expect(validateSlotSearch(all)).toEqual(all);
	expect(
		validateSlotSearch({
			tab: "details",
			view: "tracker",
			filter: 3,
			item: 3,
			kind: "some",
			state: "left",
			hint: ["Surf"],
			slot: "x",
		}),
	).toEqual({});
});

test("the items: by kind and name, the newest first or by name or number", () => {
	const item = (name: string, index: number, count: number, flags: number) => ({
		name,
		index,
		count,
		flags,
		sender: null,
		time: null,
	});
	const items = [
		item("Acro Bike", 4, 1, 2),
		item("Poké Ball", 9, 3, 0),
		item("Potion", 6, 3, 0),
		item("Surf", 0, 1, 1),
	];
	const names = (
		...args: [
			Parameters<typeof shownItems>[1],
			"name" | "count" | "newest",
			"asc" | "desc",
		]
	) =>
		shownItems(items, args[0], { key: args[1], dir: args[2] }).map(
			(i) => i.name,
		);
	const all = { filter: "" };
	expect(names(all, "newest", "desc")).toEqual([
		"Poké Ball",
		"Potion",
		"Acro Bike",
		"Surf",
	]);
	expect(names(all, "name", "asc")).toEqual([
		"Acro Bike",
		"Poké Ball",
		"Potion",
		"Surf",
	]);
	// As many: the newest first.
	expect(names(all, "count", "desc")).toEqual([
		"Poké Ball",
		"Potion",
		"Acro Bike",
		"Surf",
	]);
	expect(names({ filter: " poke" }, "newest", "desc")).toEqual(["Poké Ball"]);
	expect(names({ filter: "", kind: "filler" }, "newest", "asc")).toEqual([
		"Potion",
		"Poké Ball",
	]);
	expect(names({ filter: "surf", kind: "filler" }, "newest", "asc")).toEqual(
		[],
	);
});
