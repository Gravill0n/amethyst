import type { HintRow, LogicWhy, Overview, SlotLogic, SlotRow } from "./ipc.ts";
import { m } from "./paraglide/messages.js";

export type SortKey =
	| "player"
	| "game"
	| "percent"
	| "goal"
	| "activity"
	| "logic"
	| "hints";
export type SortDir = "asc" | "desc";
export type Sort<K = SortKey> = { key: K; dir: SortDir };

/** A game that hasn't connected since its room opened: its checks, items, names and hints are unknown,
 * though they come as none. */
export const neverConnected = (s: Pick<SlotRow, "state" | "total">) =>
	s.total === 0 && s.state.kind !== "Connected";

/** How many hints one of your games can request with its points: Infinity when they are free, null
 * while unknown and for the others'. */
export const hintsAvailable = (s: SlotRow) =>
	s.hint_points === null || s.hint_cost === null || neverConnected(s)
		? null
		: s.hint_cost > 0
			? Math.max(0, Math.floor(s.hint_points / s.hint_cost))
			: Number.POSITIVE_INFINITY;

/** The game that locks other slots until it receives their unlock (ap/slot.rs `SLOTLOCK`). It has no
 * logic, and its checks are sent by its own client. */
export const isSlotLock = (game: string) => game === "SlotLock";
export const isLocked = (s: SlotRow) => s.lock?.open === false;
/** What a SlotLock slot must receive for `slot` to be played. */
export const unlockItem = (slot: string) => `Unlock ${slot}`;
/** The slots that your SlotLock slot `name` locks, or did. */
export const keptBy = (o: Overview, name: string) =>
	o.slots.filter((s) => s.lock?.by === name);
/** The hint that says where the unlock of a locked slot is, if there is one. */
export const unlockHint = (hints: HintRow[], s: SlotRow) =>
	hints.find(
		(h) =>
			!h.found && h.receiving === s.lock?.by && h.item === unlockItem(s.name),
	);

/** Null when nothing can say anything about it: the logic of a game loads once it has connected. Also
 * while a game is locked: its logic doesn't know it, and nothing in it can be done. */
export const logicOf = (s: SlotRow) =>
	isLocked(s) || (s.logic?.kind === "Loading" && neverConnected(s))
		? null
		: s.logic;

/** How many checks of one of your games are in logic; null when that is unknown. */
export const inLogicOf = (s: SlotRow) => {
	const logic = logicOf(s);
	return logic?.kind === "Ready" ? logic.detail.in_logic : null;
};

const VALUE: Record<SortKey, (r: SlotRow) => string | number | null> = {
	player: (r) => r.name,
	game: (r) => r.game,
	percent: (r) => (r.total > 0 ? r.checked / r.total : null),
	goal: (r) => r.goal_status,
	activity: (r) => r.last_sent,
	logic: inLogicOf,
	hints: hintsAvailable,
};

/** Short, without a full stop. */
export const WHY_TEXT: Record<LogicWhy, () => string> = {
	no_archipelago: m.logic_why_no_archipelago,
	not_set_up: m.logic_why_not_set_up,
	no_tracker: m.logic_why_no_tracker,
	no_start: m.logic_why_no_start,
	timeout: m.logic_why_timeout,
	stopped: m.logic_why_stopped,
	no_apworld: m.logic_why_no_apworld,
	needs_yaml: m.logic_why_needs_yaml,
	bad_yaml: m.logic_why_bad_yaml,
	disabled: m.logic_why_disabled,
	generator: m.logic_why_generator,
	crash: m.logic_why_crash,
};

/** The "In logic" cell: the count, "Loading…", "No logic" and `why`, or "—" for others' slots. */
export function logicCell(logic: SlotLogic | null): {
	text: string;
	why?: string;
} {
	switch (logic?.kind) {
		case "Ready":
			return { text: String(logic.detail.in_logic) };
		case "Loading":
			return { text: m.overview_logic_loading() };
		case "Unavailable":
			return {
				text: m.overview_logic_none(),
				why: WHY_TEXT[logic.detail.why](),
			};
		default:
			return { text: "—" };
	}
}

function compare(a: string | number, b: string | number): number {
	return typeof a === "string" && typeof b === "string"
		? a.localeCompare(b)
		: // Two infinite ones are equal.
			Number(a) - Number(b) || 0;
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
		// From when checks could also be sorted by their number.
		if (s?.key === "done") s.key = "percent";
		if (
			s &&
			Object.hasOwn(VALUE, s.key) &&
			(s.dir === "asc" || s.dir === "desc")
		)
			return s;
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
	if (filter === "in_logic") return rows.filter((r) => (inLogicOf(r) ?? 0) > 0);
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
