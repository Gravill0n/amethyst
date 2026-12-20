import type { SlotRow } from "./ipc.ts";

export type SortKey =
	| "player"
	| "game"
	| "done"
	| "percent"
	| "goal"
	| "activity";
export type SortDir = "asc" | "desc";
export type Sort = { key: SortKey; dir: SortDir };

const VALUE: Record<SortKey, (r: SlotRow) => string | number | null> = {
	player: (r) => r.name,
	game: (r) => r.game,
	done: (r) => r.checked,
	percent: (r) => (r.total > 0 ? r.checked / r.total : null),
	goal: (r) => r.goal_status,
	activity: (r) => r.last_activity,
};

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
