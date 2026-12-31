import { expect, test } from "vitest";
import type { HintRow, SlotRow } from "./ipc.ts";
import {
	filterRows,
	loadFilter,
	loadSort,
	logicCell,
	openHints,
	type SortKey,
	saveFilter,
	saveSort,
	sortRows,
} from "./overview.ts";

function row(name: string, over: Partial<SlotRow> = {}): SlotRow {
	return {
		name,
		game: "Pokemon Emerald",
		mine: false,
		state: { kind: "Connected" },
		checked: 0,
		total: 100,
		goal_status: null,
		last_sent: null,
		last_item: null,
		logic: null,
		hint_points: null,
		hint_cost: null,
		stuck: false,
		...over,
	};
}

const rows = [
	row("Brock", { game: "Zelda", checked: 50, total: 100, goal_status: 20 }),
	row("Ash", { game: "Metroid", checked: 10, total: 20, last_sent: 5 }),
	row("Misty", { mine: true, game: "Zelda", checked: 3, total: 10 }),
	row("Gary", { game: "Metroid", checked: 80, total: 0, goal_status: 30 }),
	row("Ada", {
		mine: true,
		game: "Kirby",
		checked: 9,
		total: 10,
		last_sent: 1,
	}),
	row("Cleo", { game: "Zelda", checked: 50, total: 100, last_sent: 9 }),
];
const names = (r: SlotRow[]) => r.map((s) => s.name);
const KEYS: SortKey[] = [
	"player",
	"game",
	"percent",
	"goal",
	"activity",
	"logic",
	"hints",
];

test("your slots stay first for every key and direction", () => {
	for (const key of KEYS)
		for (const dir of ["asc", "desc"] as const) {
			const sorted = sortRows(rows, key, dir);
			expect(
				sorted.slice(0, 2).every((s) => s.mine),
				`${key} ${dir}`,
			).toBe(true);
			expect(sorted).toHaveLength(rows.length);
		}
});

test("player sorts by name both ways", () => {
	expect(names(sortRows(rows, "player", "asc"))).toEqual([
		"Ada",
		"Misty",
		"Ash",
		"Brock",
		"Cleo",
		"Gary",
	]);
	expect(names(sortRows(rows, "player", "desc"))).toEqual([
		"Misty",
		"Ada",
		"Gary",
		"Cleo",
		"Brock",
		"Ash",
	]);
});

test("ties break by player ascending, whatever the direction", () => {
	expect(names(sortRows(rows, "game", "asc")).slice(2)).toEqual([
		"Ash",
		"Gary",
		"Brock",
		"Cleo",
	]);
	expect(names(sortRows(rows, "game", "desc")).slice(2)).toEqual([
		"Brock",
		"Cleo",
		"Ash",
		"Gary",
	]);
});

test("percent sorts by checked/total, a zero total counting as null", () => {
	expect(names(sortRows(rows, "percent", "asc"))).toEqual([
		"Misty",
		"Ada",
		"Ash",
		"Brock",
		"Cleo",
		"Gary",
	]);
	expect(names(sortRows(rows, "percent", "desc"))).toEqual([
		"Ada",
		"Misty",
		"Ash",
		"Brock",
		"Cleo",
		"Gary",
	]);
});

test("nulls go last in both directions", () => {
	for (const dir of ["asc", "desc"] as const) {
		expect(names(sortRows(rows, "goal", dir)).slice(-2)).toEqual([
			"Ash",
			"Cleo",
		]);
		expect(names(sortRows(rows, "activity", dir)).slice(-2)).toEqual([
			"Brock",
			"Gary",
		]);
	}
	expect(names(sortRows(rows, "activity", "desc")).slice(2, 4)).toEqual([
		"Cleo",
		"Ash",
	]);
});

test("last item sent pins your slots, newest first descending, nulls last", () => {
	expect(names(sortRows(rows, "activity", "asc"))).toEqual([
		"Ada",
		"Misty",
		"Ash",
		"Cleo",
		"Brock",
		"Gary",
	]);
	expect(names(sortRows(rows, "activity", "desc"))).toEqual([
		"Ada",
		"Misty",
		"Cleo",
		"Ash",
		"Brock",
		"Gary",
	]);
});

test("sort is saved and restored, defaulting to player ascending", () => {
	const map = new Map<string, string>();
	const store = {
		getItem: (k: string) => map.get(k) ?? null,
		setItem: (k: string, v: string) => void map.set(k, v),
	};
	expect(loadSort(store)).toEqual({ key: "player", dir: "asc" });
	saveSort({ key: "percent", dir: "desc" }, store);
	expect(loadSort(store)).toEqual({ key: "percent", dir: "desc" });
	map.set("overview_sort", '{"key":"bogus","dir":"up"}');
	expect(loadSort(store)).toEqual({ key: "player", dir: "asc" });
	map.set("overview_sort", "not json");
	expect(loadSort(store)).toEqual({ key: "player", dir: "asc" });
	map.set("overview_sort", '{"key":"toString","dir":"asc"}');
	expect(loadSort(store)).toEqual({ key: "player", dir: "asc" });
});

test("a sort saved by an earlier version still loads", () => {
	const saved = (key: string) => ({
		getItem: () => `{"key":"${key}","dir":"desc"}`,
		setItem: () => {},
	});
	for (const key of ["player", "game", "percent", "goal", "activity", "logic"])
		expect(loadSort(saved(key))).toEqual({ key, dir: "desc" });
	// By number of checks done: that column now sorts by the part done.
	expect(loadSort(saved("done"))).toEqual({ key: "percent", dir: "desc" });
});

test("open hints: those not found that a game receives or holds, also as a sort", () => {
	const hint = (
		receiving: string,
		finding: string,
		found = false,
	): HintRow => ({
		receiving,
		finding,
		item: "Bow",
		location: "Well",
		entrance: "",
		found,
		status: 0,
		item_flags: 1,
	});
	const hints = [
		hint("Ada", "Ash"),
		hint("Ash", "Ada"),
		hint("Ada", "Ada"),
		hint("Ada", "Misty"),
		hint("Misty", "Ash", true),
	];
	expect(openHints(hints, "Ada")).toHaveLength(4);
	expect(openHints(hints, "Misty")).toHaveLength(1);
	// Ash's are only those with your games: not a count of his own.
	expect(names(sortRows(rows, "hints", "asc", hints))).toEqual([
		"Misty",
		"Ada",
		"Ash",
		"Brock",
		"Cleo",
		"Gary",
	]);
	expect(names(sortRows(rows, "hints", "desc", hints)).slice(0, 3)).toEqual([
		"Ada",
		"Misty",
		"Ash",
	]);
});

const noLogic = {
	kind: "Unavailable",
	detail: { why: "needs_yaml", detail: null },
} as const;

test("filter keeps all rows, rows with checks in logic, or stuck rows, in order", () => {
	const ready = (in_logic: number) => ({
		kind: "Ready" as const,
		detail: { in_logic, goal: false },
	});
	const all = [
		row("Ada", { mine: true, logic: ready(3) }),
		row("Bo", { mine: true, logic: ready(0), stuck: true }),
		row("Cy", { mine: true, logic: noLogic }),
		row("Di", { mine: true, logic: ready(1) }),
		row("Ed"),
	];
	expect(names(filterRows(all, "all"))).toEqual([
		"Ada",
		"Bo",
		"Cy",
		"Di",
		"Ed",
	]);
	expect(names(filterRows(all, "in_logic"))).toEqual(["Ada", "Di"]);
	expect(names(filterRows(all, "stuck"))).toEqual(["Bo"]);
});

test("filter is saved and restored, an invalid value falling back to all", () => {
	const map = new Map<string, string>();
	const store = {
		getItem: (k: string) => map.get(k) ?? null,
		setItem: (k: string, v: string) => void map.set(k, v),
	};
	expect(loadFilter(store)).toBe("all");
	saveFilter("stuck", store);
	expect(loadFilter(store)).toBe("stuck");
	saveFilter("in_logic", store);
	expect(loadFilter(store)).toBe("in_logic");
	map.set("overview_filter", "bogus");
	expect(loadFilter(store)).toBe("all");
	map.set("overview_filter", "toString");
	expect(loadFilter(store)).toBe("all");
});

test("each logic kind renders its label, and why there is none", () => {
	expect(
		logicCell({ kind: "Ready", detail: { in_logic: 7, goal: false } }),
	).toEqual({ text: "7" });
	expect(logicCell({ kind: "Loading" })).toEqual({ text: "Loading…" });
	expect(logicCell(noLogic)).toEqual({
		text: "No logic",
		why: "This slot's YAML is needed",
	});
	expect(logicCell(null)).toEqual({ text: "—" });
});

test("logic sorts by in-logic count, pinned and nulls last", () => {
	const ready = (n: number) =>
		({ kind: "Ready", detail: { in_logic: n, goal: false } }) as const;
	const logicRows = [
		row("Ash"),
		row("Zed", { mine: true, logic: noLogic }),
		row("Bo", { mine: true, logic: ready(3) }),
		row("Cy", { mine: true, logic: { kind: "Loading" } }),
		row("Di", { mine: true, logic: ready(9) }),
	];
	expect(names(sortRows(logicRows, "logic", "asc"))).toEqual([
		"Bo",
		"Di",
		"Cy",
		"Zed",
		"Ash",
	]);
	expect(names(sortRows(logicRows, "logic", "desc"))).toEqual([
		"Di",
		"Bo",
		"Cy",
		"Zed",
		"Ash",
	]);
});
