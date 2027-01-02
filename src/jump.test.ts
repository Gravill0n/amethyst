import { expect, test } from "vitest";
import type { Overview, SlotDetail, SlotRow } from "./ipc.ts";
import { indexGame, indexRoom, type JumpResult, search } from "./jump.ts";

const row = (name: string, game: string, mine: boolean): SlotRow => ({
	name,
	game,
	mine,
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
});
const overview = (...slots: SlotRow[]): Overview => ({
	room_id: "r1",
	room_name: "Friday multiworld",
	runner: 1,
	seed_name: "SEED",
	banner: null,
	notice: null,
	closed: false,
	chat_slot: null,
	slots,
	hints: [],
});
const ROOM = indexRoom(
	overview(
		row("Gravi_Emerald", "Pokémon Emerald", true),
		row("Gravi_Zelda", "A Link to the Past", true),
		row("Ash", "Super Metroid", false),
	),
);

/** A game's data: checks by name, with whether they are in logic. */
function slot(
	name: string,
	over: {
		missing?: Record<string, boolean | null>;
		done?: string[];
		items?: Record<string, number>;
		recent?: SlotDetail["recent"];
	},
): SlotDetail {
	return {
		name,
		game: "",
		logic: { kind: "Loading" },
		goal_status: null,
		options_from_yaml: false,
		uses_yaml: false,
		muted: false,
		items: Object.entries(over.items ?? {}).map(([name, count]) => ({
			name,
			count,
		})),
		missing: Object.entries(over.missing ?? {}).map(([name, in_logic], id) => ({
			id,
			name,
			region: null,
			in_logic,
		})),
		done: (over.done ?? []).map((name, i) => ({
			id: 1000 + i,
			name,
			region: null,
		})),
		recent: over.recent ?? [],
	};
}

const names = (groups: ReturnType<typeof search>) =>
	groups.flatMap((g) => g.results.map((r) => r.name));
const kinds = (groups: ReturnType<typeof search>) => groups.map((g) => g.kind);
const all = (groups: ReturnType<typeof search>): JumpResult[] =>
	groups.flatMap((g) => g.results);

test("every word must match, in any order, without regard to case or accents", () => {
	const index = indexGame(
		slot("Gravi_Emerald", {
			missing: {
				"Petalburg City, HM03 from Wally's Uncle": false,
				"Petalburg Woods": false,
				"Café Hall": false,
			},
		}),
		null,
	);
	expect(names(search(index, "  hm03   PETAL "))).toEqual([
		"Petalburg City, HM03 from Wally's Uncle",
	]);
	expect(names(search(index, "cafe"))).toEqual(["Café Hall"]);
	expect(names(search(index, "CAFÉ"))).toEqual(["Café Hall"]);
	expect(search(index, "petalburg cave")).toEqual([]);
});

test("names that start with the query come first, then checks in logic, done ones last", () => {
	const index = indexGame(
		slot("Gravi_Emerald", {
			missing: {
				"Deep Cave": false,
				"Hidden Cave": true,
				"Cave B": false,
				"Cave C": true,
			},
			done: ["Cave A", "Old Cave"],
		}),
		null,
	);
	expect(names(search(index, "cave"))).toEqual([
		"Cave C",
		"Cave B",
		"Cave A",
		"Hidden Cave",
		"Deep Cave",
	]);
});

test("what is left or received in one game comes before what is done or missing in another", () => {
	const index = [
		...indexGame(slot("Gravi_Emerald", { done: ["Cave 1"] }), {
			items: ["Cave Key"],
			locations: [],
		}),
		...indexGame(
			slot("Gravi_Zelda", {
				missing: { "Cave 2": false },
				items: { "Cave Map": 1 },
			}),
			null,
		),
	];
	expect(names(search(index, "cave"))).toEqual([
		"Cave Map",
		"Cave Key",
		"Cave 2",
		"Cave 1",
	]);
});

test("a check says its game and its state", () => {
	const index = indexGame(
		slot("Gravi_Emerald", {
			missing: { "Cave 1": true, "Cave 2": false, "Cave 3": null },
			done: ["Cave 4"],
		}),
		null,
	);
	const check = (id: number, name: string, state: string | null) => ({
		kind: "check",
		id,
		name,
		slot: "Gravi_Emerald",
		state,
	});
	expect(all(search(index, "cave"))).toEqual([
		check(0, "Cave 1", "in_logic"),
		check(1, "Cave 2", "out_of_logic"),
		check(2, "Cave 3", null),
		check(1000, "Cave 4", "done"),
	]);
});

test("an item received several times is one result per game, and says if it was received", () => {
	const potion = { name: "Potion", sender: "Ash", flags: 0 };
	const index = [
		...indexGame(
			slot("Gravi_Emerald", {
				items: { Potion: 3 },
				recent: [
					{ ...potion, time: 20 },
					{ ...potion, time: 10 },
				],
			}),
			{ items: ["Potion", "Super Potion"], locations: [] },
		),
		...indexGame(slot("Gravi_Zelda", {}), { items: ["Potion"], locations: [] }),
	];
	const item = (name: string, slot: string, count: number, time = null) => ({
		kind: "item",
		name,
		slot,
		count,
		time,
	});
	expect(all(search(index, "potion"))).toEqual([
		{ ...item("Potion", "Gravi_Emerald", 3), time: 20 },
		item("Potion", "Gravi_Zelda", 0),
		item("Super Potion", "Gravi_Emerald", 0),
	]);
});

test("without the names of a game's items, those it received are still found", () => {
	const index = indexGame(slot("Gravi_Emerald", { items: { Surf: 1 } }), null);
	expect(names(search(index, "surf"))).toEqual(["Surf"]);
});

test("a game's name narrows its checks and items, but doesn't find them alone", () => {
	const index = [
		...ROOM,
		...["Gravi_Emerald", "Gravi_Zelda"].flatMap((name) =>
			indexGame(
				slot(name, { missing: { Cave: true }, items: { Surf: 1 } }),
				null,
			),
		),
	];
	expect(all(search(index, "cave zelda"))).toEqual([
		{
			kind: "check",
			id: 0,
			name: "Cave",
			slot: "Gravi_Zelda",
			state: "in_logic",
		},
	]);
	expect(kinds(search(index, "zelda"))).toEqual(["game"]);
});

test("at most 5 results per group, groups in a fixed order and none empty", () => {
	const many = Array.from({ length: 9 }, (_, i) => `Shard ${i}`);
	const index = [
		...indexGame(slot("Gravi_Emerald", { done: many }), {
			items: many,
			locations: [],
		}),
		...indexRoom(
			overview(
				...many.map((n) => row(n, "Kirby", true)),
				...many.map((n) => row(`${n}b`, "Kirby", false)),
			),
		),
	];
	const groups = search(index, "shard");
	expect(kinds(groups)).toEqual(["game", "player", "item", "check"]);
	expect(groups.map((g) => g.results.length)).toEqual([5, 5, 5, 5]);
});

test("your games and the other players are found by name or by game", () => {
	expect(all(search(ROOM, "pokemon"))).toEqual([
		{ kind: "game", name: "Gravi_Emerald", game: "Pokémon Emerald" },
	]);
	expect(all(search(ROOM, "metroid"))).toEqual([
		{ kind: "player", name: "Ash", game: "Super Metroid" },
	]);
});

test("without a room only the pages and actions that need none are found", () => {
	const index = indexRoom(null);
	expect(all(search(index, "room"))).toEqual([
		{ kind: "page", name: "Rooms", page: "rooms" },
		{ kind: "action", name: "Add a room", action: "add_room" },
	]);
	expect(search(index, "hints")).toEqual([]);
	expect(all(search(ROOM, "hints"))).toEqual([
		{ kind: "page", name: "Hints", page: "hints" },
	]);
});

test("nothing typed lists what the room has, without checks and items", () => {
	const index = [
		...ROOM,
		...indexGame(
			slot("Gravi_Emerald", { missing: { Cave: true }, items: { Surf: 1 } }),
			null,
		),
	];
	expect(kinds(search(index, " "))).toEqual([
		"game",
		"player",
		"page",
		"action",
	]);
});
