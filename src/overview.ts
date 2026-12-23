import type { SlotLogic, SlotRow } from "./ipc.ts";
import { m } from "./paraglide/messages.js";

export type SortKey =
	| "player"
	| "game"
	| "done"
	| "percent"
	| "goal"
	| "activity"
	| "logic";
export type SortDir = "asc" | "desc";
export type Sort = { key: SortKey; dir: SortDir };

const VALUE: Record<SortKey, (r: SlotRow) => string | number | null> = {
	player: (r) => r.name,
	game: (r) => r.game,
	done: (r) => r.checked,
	percent: (r) => (r.total > 0 ? r.checked / r.total : null),
	goal: (r) => r.goal_status,
	activity: (r) => r.last_sent,
	logic: (r) => (r.logic?.kind === "Ready" ? r.logic.detail.in_logic : null),
};

/** "N pack errors", or nothing at 0. */
function packErrors(count: number) {
	return count > 0 ? { errors: m.overview_logic_errors({ count }) } : {};
}

/** The "In logic" cell: count (title = pack), a state label, or "—" for others' slots;
 * `errors` labels the pack-errors warning. */
export function logicCell(logic: SlotLogic | null): {
	text: string;
	title?: string;
	errors?: string;
} {
	switch (logic?.kind) {
		case "Ready":
			return {
				text: String(logic.detail.in_logic),
				title: logic.detail.pack,
				...packErrors(logic.detail.errors),
			};
		case "NoPack":
			return {
				text: m.overview_logic_none(),
				...packErrors(logic.detail.errors),
			};
		case "Loading":
			return { text: m.overview_logic_loading() };
		case "Failed":
			return { text: m.overview_logic_failed(), title: logic.detail };
		default:
			return { text: "—" };
	}
}

function compare(a: string | number, b: string | number): number {
	return typeof a === "string" && typeof b === "string"
		? a.localeCompare(b)
		: Number(a) - Number(b);
}

/** Your slots first, then `key` in `dir` with nulls last, ties by player. */
export function sortRows(rows: SlotRow[], key: SortKey, dir: SortDir) {
	const value = VALUE[key];
	const sign = dir === "asc" ? 1 : -1;
	return rows.toSorted((a, b) => {
		const va = value(a);
		const vb = value(b);
		return (
			Number(b.mine) - Number(a.mine) ||
			(va === null ? 1 : 0) - (vb === null ? 1 : 0) ||
			(va !== null && vb !== null ? sign * compare(va, vb) : 0) ||
			a.name.localeCompare(b.name)
		);
	});
}

const STORAGE_KEY = "overview_sort";
const DEFAULT: Sort = { key: "player", dir: "asc" };
type Store = Pick<Storage, "getItem" | "setItem">;

export function loadSort(store: Store = localStorage): Sort {
	try {
		const s = JSON.parse(store.getItem(STORAGE_KEY) ?? "null");
		if (s && s.key in VALUE && (s.dir === "asc" || s.dir === "desc")) return s;
	} catch {}
	return DEFAULT;
}

export function saveSort(sort: Sort, store: Store = localStorage) {
	try {
		store.setItem(STORAGE_KEY, JSON.stringify(sort));
	} catch {}
}

export const FILTERS = ["all", "in_logic", "stuck"] as const;
export type Filter = (typeof FILTERS)[number];

/** Keeps every row, the Ready ones with checks in logic, or the stuck ones; order kept. */
export function filterRows(rows: SlotRow[], filter: Filter) {
	if (filter === "in_logic")
		return rows.filter(
			(r) => r.logic?.kind === "Ready" && r.logic.detail.in_logic > 0,
		);
	if (filter === "stuck") return rows.filter((r) => r.stuck);
	return rows;
}

const FILTER_KEY = "overview_filter";

export function loadFilter(store: Store = localStorage): Filter {
	try {
		const f = store.getItem(FILTER_KEY);
		if (FILTERS.includes(f as Filter)) return f as Filter;
	} catch {}
	return "all";
}

export function saveFilter(filter: Filter, store: Store = localStorage) {
	try {
		store.setItem(FILTER_KEY, filter);
	} catch {}
}
