import type { HintNames, Overview, SlotDetail } from "./ipc.ts";
import { isSlotLock } from "./overview.ts";
import { m } from "./paraglide/messages.js";

/** What "Go to anything" finds, and what choosing it opens. `name` is shown as it is; `slot` is the
 * player name of your game that it belongs to. */
export type JumpResult =
	/** One of your games: its page. */
	| { kind: "game"; name: string; game: string }
	/** Another player: their row in the overview, as they have no page. */
	| { kind: "player"; name: string; game: string }
	| {
			kind: "page";
			name: string;
			page: "overview" | "hints" | "rooms" | "settings";
	  }
	/** Received (`count` > 0): its game's page with all items shown. Else that game's hint request,
	 * filled in. `time`: when the last one came, if it is among the newest and that is known. */
	| {
			kind: "item";
			name: string;
			slot: string;
			count: number;
			time: number | null;
	  }
	/** Its game's page, filtered by its name, in the view that has it: `in_logic`, `done`, else
	 * `left`. The state is null for one left without a ready logic. */
	| {
			kind: "check";
			/** The location's: several can have the same name, "Unknown". */
			id: number;
			name: string;
			slot: string;
			state: "in_logic" | "out_of_logic" | "done" | null;
	  }
	/** The "Add a room" page, the list of shortcuts. */
	| { kind: "action"; name: string; action: "add_room" | "shortcuts" };

type Kind = JumpResult["kind"];
/** In the order shown. What is known without reading the games comes before what loads later. */
const KINDS: Kind[] = ["game", "player", "page", "item", "check", "action"];
const LIMIT = 5;

/** A result with its text folded once, not on every key. */
type Entry = {
	result: JumpResult;
	text: string;
	/** Also matches, but not alone: a game's name would find all its checks. */
	context: string;
	/** Lower first, among those that start with the query and among the others. */
	rank: 0 | 1 | 2;
};

/** For comparing without case and accents. */
export const fold = (s: string) =>
	s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

const entry = (
	result: JumpResult,
	context = "",
	rank: Entry["rank"] = 0,
): Entry => ({
	result,
	text: fold("game" in result ? `${result.name}\n${result.game}` : result.name),
	context,
	rank,
});

/** The pages, actions, games and players: all that is found before the games are read. */
export function indexRoom(o: Overview | null): Entry[] {
	const page = (page: (JumpResult & { kind: "page" })["page"], name: string) =>
		entry({ kind: "page", name, page });
	return [
		...(o?.slots ?? []).map(({ mine, name, game }) =>
			entry({ kind: mine ? "game" : "player", name, game }),
		),
		...(o
			? [
					page("overview", m.sidebar_overview()),
					page("hints", m.hints_heading()),
				]
			: []),
		page("rooms", m.rooms_heading()),
		page("settings", m.settings_heading()),
		entry({ kind: "action", name: m.rooms_add(), action: "add_room" }),
		entry({
			kind: "action",
			name: m.shortcuts_heading(),
			action: "shortcuts",
		}),
	];
}

/** The checks and items of one of your games. Without `names`, only the items it received. An item
 * is there once, however many it received. */
export function indexGame(slot: SlotDetail, names: HintNames | null): Entry[] {
	const context = fold(slot.name);
	const check = (
		{ id, name }: { id: number; name: string },
		state: (JumpResult & { kind: "check" })["state"],
		rank: Entry["rank"],
	) =>
		entry({ kind: "check", id, name, slot: slot.name, state }, context, rank);
	const item = (name: string, count: number, time: number | null) =>
		entry(
			{ kind: "item", name, slot: slot.name, count, time },
			context,
			count ? 0 : 1,
		);
	const received = new Set(slot.items.map((it) => it.name));
	// Its page has no list of checks.
	const { missing, done } = isSlotLock(slot.game)
		? { missing: [], done: [] }
		: slot;
	return [
		...slot.items.map((it) => item(it.name, it.count, it.time)),
		...(names?.items ?? [])
			.filter((n) => !received.has(n))
			.map((n) => item(n, 0, null)),
		...missing.map((c) =>
			c.in_logic
				? check(c, "in_logic", 0)
				: check(c, c.in_logic === null ? null : "out_of_logic", 1),
		),
		...done.map((c) => check(c, "done", 2)),
	];
}

/** The best results of each kind that has some. Equal ones keep the order of the index. With nothing
 * typed: all but checks and items, where any five of thousands would say nothing. */
export function search(
	index: Entry[],
	query: string,
): { kind: Kind; results: JumpResult[] }[] {
	const words = fold(query).split(/\s+/).filter(Boolean);
	const start = words.join(" ");
	const matches = ({ text, context, result: { kind } }: Entry) =>
		words.length
			? words.some((w) => text.includes(w)) &&
				words.every((w) => text.includes(w) || context.includes(w))
			: kind !== "item" && kind !== "check";
	const found = new Map(
		KINDS.map((k) => [k, Array.from({ length: 6 }, (): JumpResult[] => [])]),
	);
	for (const e of index) {
		if (!matches(e)) continue;
		const rank = e.rank + (e.text.startsWith(start) ? 0 : 3);
		const same = found.get(e.result.kind)?.[rank];
		if (same && same.length < LIMIT) same.push(e.result);
	}
	return [...found]
		.map(([kind, ranks]) => ({ kind, results: ranks.flat().slice(0, LIMIT) }))
		.filter((g) => g.results.length > 0);
}
