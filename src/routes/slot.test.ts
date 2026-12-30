import { expect, test } from "vitest";
import type { SlotDetail } from "../ipc.ts";
import { groupChecks } from "./slot.tsx";

type Check = SlotDetail["missing"][number];
let id = 0;
const check = (
	name: string,
	region: string | null,
	in_logic: boolean | null = false,
): Check => ({ id: ++id, name, region, in_logic });

/** Each group as [region, in logic, left, names of the checks the filter keeps]. */
const summary = (missing: Check[], filter = "") =>
	groupChecks(missing, filter).map((g) => [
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
	const groups = groupChecks(missing, "");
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
		groupChecks([check("Ball", "Cave"), check("Coin", null)], "zzz").flatMap(
			(g) => g.checks,
		),
	).toEqual([]);
});
