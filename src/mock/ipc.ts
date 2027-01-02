// Mocked Tauri backend for `pnpm dev:mock` and Playwright. Loaded only through a dynamic import
// in main.tsx when VITE_MOCK_IPC === "1", so it never ships in the production build.
// https://v2.tauri.app/develop/tests/mocking/
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import {
	type ChatEntry,
	type ChatLine,
	type ChatPart,
	type HintNames,
	type HintRow,
	type LogicSetup,
	LogicWhy,
	type NotifyTypes,
	type Overview,
	type ProbeSlot,
	type ReceivedItem,
	type RoomEdit,
	type RoomNote,
	type RoomPage,
	type RoomProbe,
	type RoomSummary,
	type SaveRoomInput,
	type SlotDetail,
	type SlotLogic,
	type SlotRow,
	type UpdateRoomInput,
	type WebTracker,
} from "../ipc.ts";
import { isSlotLock, unlockItem } from "../overview.ts";
import { m } from "../paraglide/messages.js";

const NAMES = [
	"Gravi_Emerald",
	"Gravi_Zelda",
	"Ash",
	"Misty",
	"Brock",
	"Gary",
	"Link",
	"Zelda",
	"Samus",
	"Kirby",
	"Ness",
	"Lucas",
];
const GAMES = ["Pokemon Emerald", "A Link to the Past", "Super Metroid"];
const SLOTS: ProbeSlot[] = NAMES.map((name, i) => ({
	slot: i + 1,
	name,
	game: GAMES[i % GAMES.length],
}));
const PROBE: RoomProbe = { seed_name: "MOCKSEED", team: 0, slots: SLOTS };
const MY_SLOTS = ["Gravi_Emerald", "Gravi_Zelda"];

// Like rooms.json: no password, only `has_password`.
type MockRoom = RoomSummary & {
	known_slot: string;
	slots: ProbeSlot[];
	web_tracker: WebTracker | null;
	team: number;
};

const MOCK_LOGIC = ["Loading", "Stuck", ...LogicWhy.options] as const;
type MockLogic = (typeof MOCK_LOGIC)[number];
/** The reasons that stop the room's one helper, so all of your slots; the others are one slot's. */
const EVERY_SLOT: (MockLogic | null)[] = [
	"no_archipelago",
	"not_set_up",
	"no_tracker",
	"no_start",
	"stopped",
];

export type MockState = {
	rooms: MockRoom[];
	active: string | null;
	noKeyring: boolean;
	banner: Overview["banner"];
	notice: Overview["notice"];
	ticks: number;
	nextId: number;
	/** The chat slot is reconnecting: sending as it fails. */
	chatDown: boolean;
	/** The room closed. */
	closed?: boolean;
	reopenFails?: boolean;
	chat: ChatEntry[];
	chatNextId: number;
	/** `Overview.runner`: bumped by every restart, which empties the chat and restarts its ids. */
	runner: number;
	/** Unix ms of each slot's last item send. */
	lastSent: Record<string, number>;
	/** Every item each slot received, newest first; absent in state saved before it existed. */
	received?: Record<string, OneItem[]>;
	/** `mockLogic` (see `seedMock`). */
	logic: MockLogic | null;
	/** `mockDetail`: what goes with the reason in `logic`. */
	detail?: string | null;
	/** `mockRetry=fail`: a retry ends in the same reason. */
	retryFails?: boolean;
	/** The slots of a room just added whose logic isn't loaded yet: one more is at each tick. */
	adding?: string[];
	/** Retried: the slots without logic load until the next tick. */
	retrying?: boolean;
	/** `mockNeverConnected`: the state of your first slot, which has no data yet. */
	neverConnected?: "Connecting" | "Refused";
	/** `mockGoalDone`: your first slot reached its goal. */
	goalDone?: boolean;
	/** `mockYamlOptions`, or a YAML was chosen: your first slot uses one, also for its options. */
	yamlOptions?: boolean;
	/** `mockYaml`: what each choose_slot_yaml finds; the last one stays. */
	yamls?: string[];
	/** `mockRegions`; absent means the usual MISSING. */
	regions?: number;
	/** `mockSetPrefsError`: set_slot_muted, set_notify_types and set_system_notes fail. */
	setPrefsError?: boolean;
	/** `mockGetPrefsError`: get_notify_types fails. */
	getPrefsError?: boolean;
	/** `mockLocaleError`: set_locale fails. */
	localeError?: boolean;
	/** `mockHintError`: request_hint fails with this HintError, or throws (`throw`). */
	hintError?: string | null;
	/** Silenced slots by name; absent until one is. */
	muted?: Record<string, boolean>;
	/** Which types of notification are on; absent means all. */
	notifyTypes?: NotifyTypes;
	/** Whether the system shows the notifications too; absent means no. */
	systemNotes?: boolean;
	/** Hints about your slots, unsorted; absent in state saved before they existed. */
	hints?: HintRow[];
	/** Your slots' hint points by name. */
	hintPoints?: Record<string, number>;
	/** The user's Archipelago, null when none is found; absent in state saved before it existed. */
	setup?: LogicSetup | null;
	/** `mockSetup=error`: choose_archipelago and set_up_helper fail. */
	setupError?: boolean;
	/** `mockNames=long`. */
	longNames?: boolean;
	/** Newest first, of all rooms; absent in state saved before they existed. */
	notes?: RoomNote[];
	/** `mockReadNotesError`: read_notes fails. */
	readNotesError?: boolean;
	/** What probe_room finds beside SLOTS. */
	morePlayers: ProbeSlot[];
};

const READY_SETUP: LogicSetup = {
	path: "/home/player/Applications/Archipelago_0.6.8_linux-x86_64.AppImage",
	version: "0.6.8",
	chosen: true,
	worlds: "/home/player/.local/share/Archipelago/worlds",
	helper: "Ready",
	tracker: true,
	apworlds: 28,
	players: "/home/player/.local/share/Archipelago/Players",
	yamls: 8,
};
const FOUND_SETUP: LogicSetup = {
	...READY_SETUP,
	chosen: false,
	helper: "Missing",
	tracker: false,
	apworlds: 27,
	yamls: 0,
};
/** By `mockSetup`, else by `mockLogic` for the reasons that Settings can fix. */
const SETUPS: Record<string, LogicSetup | null> = {
	none: null,
	found: FOUND_SETUP,
	outdated: { ...READY_SETUP, helper: "Outdated" },
	no_tracker: { ...READY_SETUP, tracker: false, apworlds: 27 },
	ready: READY_SETUP,
	error: { ...FOUND_SETUP, apworlds: null, yamls: null },
	no_archipelago: null,
	not_set_up: { ...FOUND_SETUP, tracker: true },
};

const BANNERS: Overview["banner"][] = [
	"PasswordRejected",
	"PasswordUnavailable",
	"WebTrackerUnavailable",
];

const MOCK_TRACKER: WebTracker = {
	base: "https://archipelago.gg",
	room_id: "MOCKROOM",
	tracker_id: "MOCKTRACKER",
};

const PLACES = [
	"Granite Cave",
	"Meteor Falls",
	"Mt. Chimney",
	"Petalburg Woods",
	"Route 104",
	"Route 110",
	"Rusturf Tunnel",
	"Safari Zone",
];
/** A slot's missing locations, sorted by name like Rust; the last one has no region. */
const MISSING = PLACES.flatMap((place, i) =>
	[1, 2, 3].map((n) => ({
		id: 1000 + i * 10 + n,
		name: `${place} - Item ${n}`,
		region: place === "Safari Zone" && n === 3 ? null : place,
	})),
);
/** For `mockRegions`: 4 checks per region, 5 in the first 60 (700 regions have 2,860), and a first
 * region with a long name. */
const manyMissing = (regions: number) =>
	Array.from({ length: regions }, (_, i) => {
		const n = String(i + 1).padStart(3, "0");
		const region = i ? `Region ${n}` : `Region ${n} ${"LongName".repeat(20)}`;
		return Array.from({ length: i < 60 ? 5 : 4 }, (_, j) => ({
			id: 10_000 + i * 10 + j,
			name: `${region} - Item ${j + 1}`,
			region,
		}));
	}).flat();
/** What one hint costs each of your slots (Rust derives it from the room's % and the slot's total). */
const HINT_COST: Record<string, number> = {
	Gravi_Emerald: 5,
	Gravi_Zelda: 6,
	// Only yours with `mockSlotLock`, or `mockMine`, where it has no points.
	Ash: 5,
};
const HINT_POINTS: Record<string, number> = {
	Gravi_Emerald: 12,
	Gravi_Zelda: 2,
};
/** Hint autocomplete per game, sorted like Rust; your Emerald slot's locations are its MISSING. */
const HINT_NAMES: Record<string, HintNames> = {
	"Pokemon Emerald": {
		items: [
			"Acro Bike",
			"Dynamo Badge",
			"Mach Bike",
			"Potion",
			"Stone Badge",
			"Super Potion",
			"Surf",
		],
		locations: MISSING.map((x) => x.name),
	},
	"A Link to the Past": {
		items: [
			"Bow",
			"Hookshot",
			"Ice Trap",
			"Progressive Glove",
			"Progressive Sword",
			"Rupees (20)",
		],
		locations: [
			"Eastern Palace - Big Key Chest",
			"Eastern Palace - Compass Chest",
			"Kakariko Well - Top",
			"Link's House",
			"Sanctuary",
		],
	},
	SlotLock: {
		items: ["Gravi_Emerald", "Gravi_Zelda", "Misty", "Brock"].map(unlockItem),
		locations: ["Free Item Gravi_Zelda 1", "Free Item Misty 1"],
	},
};
/** For `mockSlotLock`: Ash's. */
const LOCKS = ["Gravi_Emerald", "Gravi_Zelda", "Misty", "Brock"];
const hintRow = (
	receiving: string,
	finding: string,
	item: string,
	location: string,
	more: Partial<HintRow> = {},
): HintRow => ({
	receiving,
	finding,
	item,
	location,
	entrance: "",
	found: false,
	status: 0,
	item_flags: 1,
	...more,
});
/** For you and against you, found and unfound, every non-default status, an entrance, and one
 * between your own two slots. Items are named from the receiver's game, locations from the finder's. */
const SEED_HINTS: HintRow[] = [
	hintRow("Gravi_Emerald", "Link", "Mach Bike", "Route 119 - Hidden Item", {
		status: 30,
	}),
	hintRow("Gravi_Zelda", "Zelda", "Hookshot", "Swamp Palace - Big Chest", {
		entrance: "Misery Mire",
	}),
	hintRow("Gravi_Zelda", "Gary", "Ice Trap", "Norfair - Ice Beam", {
		status: 20,
		item_flags: 4,
	}),
	hintRow("Ash", "Gravi_Emerald", "Morph Ball", "Route 104 - Item 2", {
		status: 10,
	}),
	hintRow(
		"Gravi_Zelda",
		"Gravi_Emerald",
		"Progressive Glove",
		"Rusturf Tunnel - Item 1",
	),
	hintRow("Gravi_Emerald", "Ash", "Acro Bike", "Brinstar - Charge Beam", {
		found: true,
		status: 40,
	}),
	hintRow("Samus", "Gravi_Zelda", "Missile", "Eastern Palace - Big Key Chest", {
		found: true,
		status: 40,
		item_flags: 0,
	}),
];

const long = (s: string) => `${s}${"LongUnbroken".repeat(5)}`;
/** For `mockNames=long`: what the app gets in place of each of these, wherever it comes. */
const LONG_NAMES: Record<string, string> = {
	...Object.fromEntries(
		[
			"Gravi_Emerald",
			"Ash",
			"Kirby",
			"Room 1",
			"Pokemon Emerald",
			"Surf",
			"Mach Bike",
			"Granite Cave",
			"Granite Cave - Item 1",
			"Granite Cave - Hidden Item 1",
			"Route 119 - Hidden Item",
			"Misery Mire",
		].map((s) => [s, long(s)]),
	),
	Gravi_Zelda: "50%/?#<b>&x</b>",
	"archipelago.gg:38280": `${long("archipelago")}.gg:38280`,
	"archipelago.gg:38282": `${long("archipelago")}.gg:38282`,
};
const SHORT_NAMES = Object.fromEntries(
	Object.entries(LONG_NAMES).map(([short, name]) => [name, short]),
);
/** `value` with every string that is in `names` replaced. */
const rename = <T>(value: T, names: Record<string, string>): T =>
	JSON.parse(JSON.stringify(value ?? null), (_, v) =>
		typeof v === "string" && Object.hasOwn(names, v) ? names[v] : v,
	);

/** Like Rust's order. */
const byName = (a: { name: string }, b: { name: string }) =>
	a.name < b.name ? -1 : a.name > b.name ? 1 : 0;

/** Like room.rs `is_stuck`. */
const isStuck = (
	logic: SlotLogic | null,
	goal: number | null,
	checked: number,
	total: number,
) =>
	logic?.kind === "Ready" &&
	logic.detail.in_logic === 0 &&
	goal !== 30 &&
	checked < total;

// Chat parts, as ap/print.rs renders them.
const text = (t: string): ChatPart => ({ kind: "text", text: t });
const player = (name: string): ChatPart =>
	MY_SLOTS.includes(name)
		? { kind: "player", text: name, mine: true }
		: { kind: "player", text: name };
const item = (name: string, flags: number): ChatPart => ({
	kind: "item",
	text: name,
	flags,
});
const loc = (name: string): ChatPart => ({ kind: "location", text: name });
const slotNo = (name: string) => NAMES.indexOf(name) + 1;
const plain = (kind: string, t: string): ChatLine => ({
	kind,
	parts: [text(t)],
});

function itemSend(
	from: string,
	to: string,
	name: string,
	flags: number,
	at: string,
): ChatLine {
	const what =
		from === to
			? [player(from), text(" found their "), item(name, flags)]
			: [
					player(from),
					text(" sent "),
					item(name, flags),
					text(" to "),
					player(to),
				];
	return {
		kind: "ItemSend",
		parts: [...what, text(" ("), loc(at), text(")")],
		item_send: [slotNo(from), slotNo(to)],
	};
}

/** Like Rust's `concerned`: those of `mine` that an item, a hint or a goal names, or the one that got
 * the answer. */
function concerned(line: ChatLine, mine: string[], asker: string | null) {
	const named = line.parts.filter((p) => p.kind === "player");
	const about: Record<string, (string | null)[]> = {
		ItemSend: named.map((p) => p.text),
		Hint: named.map((p) => p.text),
		Goal: [line.parts[0].text.split(" (Team")[0]],
		CommandResult: [asker],
	};
	return mine.filter((n) => about[line.kind]?.includes(n)).sort();
}

/** An item received on its own, before it is counted with its equals. */
type OneItem = Omit<ReceivedItem, "count" | "index">;
/** Received before Amethyst connected, so without a time. */
const received = (
	name: string,
	sender: string | null,
	flags: number,
): OneItem => ({ name, sender, flags, time: null });
const SEED_ITEMS: Record<string, OneItem[]> = {
	Gravi_Emerald: [
		received("Surf", "Ash", 1),
		received("Potion", "Gravi_Emerald", 0),
		received("Stone Badge", "Misty", 1),
		received("Potion", null, 0),
		received("Acro Bike", "Ash", 2),
		received("Potion", null, 0),
		received("Potion", null, 0),
	],
	Gravi_Zelda: [
		received("Bow", "Gravi_Zelda", 2),
		received("Progressive Sword", "Gravi_Emerald", 1),
		received("Rupees (20)", "Samus", 0),
		received("Progressive Sword", "Link", 1),
		received("Rupees (20)", null, 0),
		received("Rupees (20)", null, 0),
	],
};

/** One line of every kind the chat panel renders. */
const SEED_CHAT: ChatLine[] = [
	plain(
		"Join",
		"Ash (Team #1) playing Pokemon Emerald has joined. Client(0.6.2), ['AP'].",
	),
	itemSend("Ash", "Gravi_Emerald", "Surf", 1, "Route 110"),
	itemSend("Gravi_Zelda", "Gravi_Zelda", "Bow", 2, "Eastern Palace"),
	itemSend("Link", "Misty", "Ice Trap", 4, "Kakariko Well"),
	{
		kind: "Hint",
		parts: [
			text("[Hint]: "),
			player("Gravi_Emerald"),
			text("'s "),
			item("Hookshot", 1),
			text(" is at "),
			loc("Swamp Palace"),
			text(" in "),
			player("Zelda"),
			text("'s World ("),
			{ kind: "entrance", text: "Misery Mire" },
			text("). "),
			{ kind: "hint_status", text: "(priority)", flags: 30 },
		],
	},
	plain("Chat", "Misty: anyone has my Surf?"),
	plain("ServerChat", "[Server]: The room closes in 2 hours."),
	plain("Countdown", "[Server]: Starting countdown of 3s"),
	plain("CommandResult", "Unknown command: !foo"),
	plain("Goal", "Brock (Team #1) has completed their goal."),
	plain("Part", "Ash (Team #1) has left the game."),
];

/** As many as Rust keeps per room. */
const MAX_NOTES = 200;
const DAY = 24 * 60 * 60_000;

/** `n` notifications of room `room`, from 2 minutes to days old, the newer half unread. Their texts are
 * the ones Rust builds (notify.rs), in the language of the moment. */
function seedNotes(n: number, room: string, now: number): RoomNote[] {
	if (!n) return [];
	const opened = (cause: string, count: number) =>
		m.notify_opened({ cause, checks: m.notify_checks_many({ count }) });
	const since = (title: string) => `${title} · ${m.notify_since_last_time()}`;
	const [emerald, zelda] = MY_SLOTS;
	const texts: Pick<RoomNote, "kind" | "slot" | "title" | "body">[] = [
		{
			kind: "goal",
			slot: emerald,
			title: m.notify_unstuck({ name: emerald }),
			body: [
				m.notify_goal_in_logic(),
				opened("Surf", 12),
				m.notify_hint_one({ item: "Mach Bike", finding: "Link" }),
			].join("\n"),
		},
		{
			kind: "hint",
			slot: zelda,
			title: zelda,
			body: m.notify_hint_one({ item: "Hookshot", finding: "Zelda" }),
		},
		{
			kind: "goal",
			slot: null,
			title: m.notify_goal_reached_one({ name: "<b>Kirby</b>" }),
			body: "Pokemon Emerald",
		},
		{
			kind: "hint",
			slot: emerald,
			title: emerald,
			body: m.notify_hint_from_you({
				receiving: "<b>Ash</b>",
				item: "Morph Ball",
				location: "Route 104 - Item 2",
			}),
		},
		{
			kind: "checks",
			slot: zelda,
			title: zelda,
			body: opened("Hookshot", 2),
		},
		{
			kind: "checks",
			slot: emerald,
			title: since(emerald),
			body: [
				opened(m.notify_items({ count: 3 }), 7),
				m.notify_hint_many({ count: 2 }),
			].join("\n"),
		},
		{
			kind: "checks",
			slot: zelda,
			title: m.notify_unstuck({ name: zelda }),
			body: "A Link to the Past",
		},
		{
			kind: "goal",
			slot: null,
			title: m.notify_goal_reached_many({ count: 3 }),
			body: "Brock, Gary, Samus",
		},
		{
			kind: "checks",
			slot: emerald,
			title: emerald,
			body: m.notify_checks_one(),
		},
	];
	return Array.from({ length: Math.min(n, MAX_NOTES) }, (_, i) => {
		const time = now - 120_000 - Math.round(4 * DAY * (i / n) ** 3) - i;
		const read = i >= n / 2;
		return { room, id: time, time, ...texts[i % texts.length], read };
	});
}

/**
 * Mock state seeded from `?mockRooms=N&mockActive=1` (room-1 is the active one).
 * `mockMine=<n>`: the first n slots are yours, up to 12 (by default 2).
 * `mockNoKeyring=1` makes deleting a password room, or clearing its password, send a notification
 * that it is still in the keyring, and saving any password give SecretStoreUnavailable (like Rust).
 * With `mockBanner=PasswordUnavailable`, activate_room can read the password again, unless
 * `mockNoKeyring=1`.
 * Password "nokeyring" (save_room, update_room Set) gives SecretStoreUnavailable too.
 * activate_room, save_room, and update_room on the active room, start the room like Rust: a new
 * `runner`, an empty chat, ids from 0.
 * `mockPlayers=<n>`: probe_room finds n more players.
 * probe_room for slot `othseed` finds seed "OTHER" (update_room then gives SeedChanged).
 * `mockKnownSlot=othseed` seeds rooms with that known slot, so the edit screen's re-probe finds OTHER.
 * `mockBanner=PasswordRejected|PasswordUnavailable|WebTrackerUnavailable` sets the active room's banner.
 * `mockSlotLock=1`: Ash is yours too and plays SlotLock, with 20 hint points and hints at 5. It locks
 * LOCKS: Gravi_Emerald and Brock are open, the unlock of Misty is hinted, that of Gravi_Zelda isn't.
 * `mockWebTracker=1`: rooms are hosted and other players' rows show the WebTracker state.
 * `mockRoomId=<id>` sets their tracker's room_id; `notfound`, `offline` and `noport` make resolve_room_page
 * fail or find no port, `none` gives a /tracker/ link (no room_id).
 * `mockChatDown=1`: the chat slot is reconnecting, so sending as it gives NotConnected.
 * `mockClosed=1`: the room closed; reopen_room opens it again, or fails with `mockClosed=fail`.
 * `mockNeverConnected=Connecting|Refused`: your first slot hasn't connected since the room opened, so
 * like Rust it has no checks, items, names, points or hints of its own, and its logic is Loading.
 * `mockPortChanged=1`: the overview carries the "port changed" notice (archipelago.gg:38282).
 * Logic: your slots are Ready. Your first one's in_logic is 5 and grows with ticks, its goal out of
 * logic; the other's stays at 3, its goal in logic. Others' rows have none. `mockLogic=Loading`,
 * `Stuck` (Ready with 0 in logic for good) and the reasons about one slot (`needs_yaml`…) change your
 * first slot only; `no_archipelago`, `not_set_up`, `no_tracker`, `no_start` and `stopped` all yours.
 * `mockDetail=<text>` is that reason's detail: a code for the YAML ones (`several`, `wrong_name`…),
 * else any text. retry_logic (also run by set_up_helper and choose_archipelago) makes the slots without
 * logic load until the next tick, then gives them what `mockSetup` allows; `mockRetry=fail`: the same
 * reason again. `mockGoalDone=1`: your first slot's goal is done. `mockYamlOptions=1`: it uses a
 * YAML, also for its options.
 * `mockYaml=<a,b…>` is what each choose_slot_yaml finds, by default `wrong_game,ok`; the last one stays.
 * `ok`: your first slot uses it, and loads like after a retry if it had no logic; `cancel`; `gone`: the
 * room is no longer running; else the code of a refusal.
 * `mockRegions=<n>`: your slots' missing locations are in n regions, about 4 in each.
 * Checks done: 0 for Gravi_Emerald, 7 and one more per tick for Gravi_Zelda. Yours at place n in the room
 * (from 0) has 7n and n % 3 more per tick, taken from its missing locations until 6 are left.
 * Hints: SEED_HINTS about your slots (`mockHints=0`: none); Gravi_Emerald has 12 hint points and pays
 * 5 per hint, Gravi_Zelda 2 and 6. request_hint checks like Rust, then adds an unfound hint (Item:
 * received by the slot; Location: found by the slot there) and takes the cost.
 * `mockHintError=<HintError>` makes request_hint fail with it once its checks pass (no hint, no
 * points spent); `mockHintError=throw` makes it throw instead.
 * set_slot_muted saves without a restart; `mockSetPrefsError=1` makes it fail once its checks pass.
 * set_notify_types saves which types of notification are on (all at first) and fails with
 * `mockSetPrefsError=1` too, as does set_system_notes (off at first); `mockGetPrefsError=1` makes get_notify_types fail.
 * `mockLocaleError=1` makes set_locale fail.
 * `mockSetup=none|found|outdated|no_tracker|ready|error` (by default ready, or what `mockLogic` says is
 * missing; then only the helper is for `not_set_up`): the user's Archipelago.
 * `found` is only proposed, with no helper and no Universal Tracker. choose_archipelago picks the
 * one shown, or the usual one with `none`; `error` is `found`, but it refuses the file,
 * set_up_helper can't write and the two folders can't be read.
 * A room just added has no logic at first: one of your slots gets its own at each tick.
 * `mockNames=long`: the first room, its server, your first game, two other players, an item received, an
 * item hinted, and a region have long names without a space, and your second player's has `/?#%` and HTML
 * (LONG_NAMES).
 * `mockNotes=<n>`: the first room has n notifications, at most 200 (`seedNotes`); by default none.
 * `window.__mockNote({...})` adds one, of the active room unless told otherwise, and sends it.
 * `mockReadNotesError=1` makes read_notes fail.
 * `mockTicks=0`: nothing happens by itself every 2 s, only on `window.__mockTick()`.
 */
export function seedMock(params: URLSearchParams): MockState {
	const webTracker = params.get("mockWebTracker") === "1";
	const roomId = params.get("mockRoomId") ?? MOCK_TRACKER.room_id;
	const tracker = {
		...MOCK_TRACKER,
		room_id: roomId === "none" ? null : roomId,
	};
	const slotLock = params.get("mockSlotLock") === "1";
	const mine = NAMES.slice(
		0,
		Number(params.get("mockMine")) || (slotLock ? 3 : 2),
	);
	const rooms: MockRoom[] = Array.from(
		{ length: Number(params.get("mockRooms") ?? 0) },
		(_, i) => ({
			id: `room-${i + 1}`,
			name: `Room ${i + 1}`,
			server: `archipelago.gg:3828${i}`,
			has_password: i % 2 === 0,
			known_slot: params.get("mockKnownSlot") ?? MY_SLOTS[0],
			seed_name: `SEED${i + 1}`,
			my_slots: mine,
			slots: slotLock
				? SLOTS.map((x) => (x.name === "Ash" ? { ...x, game: "SlotLock" } : x))
				: SLOTS,
			web_tracker: webTracker ? tracker : null,
			team: 0,
		}),
	);
	const banner = params.get("mockBanner") as Overview["banner"];
	const now = Date.now();
	const logic = MOCK_LOGIC.find((l) => l === params.get("mockLogic")) ?? null;
	const never = params.get("mockNeverConnected");
	return {
		rooms,
		active: params.get("mockActive") === "1" && rooms[0] ? rooms[0].id : null,
		noKeyring: params.get("mockNoKeyring") === "1",
		banner: BANNERS.includes(banner) ? banner : null,
		notice:
			params.get("mockPortChanged") === "1"
				? { kind: "PortChanged", detail: { server: "archipelago.gg:38282" } }
				: null,
		ticks: 0,
		nextId: rooms.length + 1,
		chatDown: params.get("mockChatDown") === "1",
		closed: params.get("mockClosed") !== null,
		reopenFails: params.get("mockClosed") === "fail",
		chat: SEED_CHAT.map((line, i) => ({
			id: i,
			time: now - (SEED_CHAT.length - i) * 60_000,
			line,
			slots: concerned(line, mine, mine[0]),
		})),
		chatNextId: SEED_CHAT.length,
		runner: 1,
		lastSent: {},
		received: {
			...SEED_ITEMS,
			...(slotLock && {
				Ash: [
					received(unlockItem("Brock"), "Gravi_Emerald", 1),
					received(unlockItem("Gravi_Emerald"), null, 1),
				],
			}),
		},
		logic,
		detail: params.get("mockDetail"),
		retryFails: params.get("mockRetry") === "fail",
		neverConnected:
			never === "Connecting" || never === "Refused" ? never : undefined,
		goalDone: params.get("mockGoalDone") === "1",
		yamlOptions: params.get("mockYamlOptions") === "1",
		yamls: (params.get("mockYaml") ?? "wrong_game,ok").split(","),
		regions: Number(params.get("mockRegions")) || undefined,
		setPrefsError: params.get("mockSetPrefsError") === "1",
		readNotesError: params.get("mockReadNotesError") === "1",
		getPrefsError: params.get("mockGetPrefsError") === "1",
		localeError: params.get("mockLocaleError") === "1",
		hintError: params.get("mockHintError"),
		hints:
			params.get("mockHints") === "0"
				? []
				: [
						...SEED_HINTS.map((h) => ({ ...h })),
						...(slotLock
							? [hintRow("Ash", "Link", unlockItem("Misty"), "Sanctuary")]
							: []),
					],
		hintPoints: { ...HINT_POINTS, ...(slotLock && { Ash: 20 }) },
		setup:
			SETUPS[
				params.get("mockSetup") ?? (logic && logic in SETUPS ? logic : "ready")
			],
		setupError: params.get("mockSetup") === "error",
		longNames: params.get("mockNames") === "long",
		notes: rooms[0]
			? seedNotes(Number(params.get("mockNotes")), rooms[0].id, now)
			: [],
		morePlayers: Array.from(
			{ length: Number(params.get("mockPlayers")) },
			(_, i) => ({
				slot: SLOTS.length + i + 1,
				name: `Player_${i + 1}`,
				game: GAMES[i % GAMES.length],
			}),
		),
	};
}

/** `state` is mutated in place, so callers can persist it. */
export function createMock(
	params: URLSearchParams,
	state: MockState = seedMock(params),
) {
	const s = state;
	/** Every command received, in order, for tests to inspect. */
	const calls: { cmd: string; args: unknown }[] = [];
	/** Chat ids below this were already emitted (or loaded with get_chat). */
	let emittedId = s.chatNextId;
	let revision = 0;

	const setup = () => (s.setup === undefined ? READY_SETUP : s.setup);
	const activeRoom = () => s.rooms.find((r) => r.id === s.active);

	/** Like a new Rust runner: a new id, an empty chat buffer whose ids start at 0, and the items
	 * received so far without their times. */
	function restart() {
		s.runner++;
		for (const [name, items] of Object.entries(s.received ?? {}))
			s.received = {
				...s.received,
				[name]: items.map((it) => ({ ...it, time: null })),
			};
		s.chat = [];
		s.chatNextId = 0;
		emittedId = 0;
	}

	/** Like Rust: your first slot in room order; none when nothing connects. */
	function chatSlot(room: MockRoom): string | null {
		if (s.banner === "PasswordUnavailable") return null;
		return room.slots.find((x) => room.my_slots.includes(x.name))?.name ?? null;
	}

	/** `asker`: who gets this answer to a command. */
	function addChat(line: ChatLine, asker: string | null = null) {
		const slots = concerned(line, activeRoom()?.my_slots ?? [], asker);
		s.chat.push({ id: s.chatNextId++, time: Date.now(), line, slots });
		if (s.chat.length > 2000) s.chat.shift();
	}

	/** Keeps a new notification, like Rust's history, and gives it as the app gets it. */
	function addNote(more: Partial<RoomNote> = {}): RoomNote {
		const notes = s.notes ?? [];
		const note: RoomNote = {
			room: s.active,
			id: Math.max(Date.now(), ...notes.map((n) => n.id + 1)),
			time: Date.now(),
			kind: "checks",
			slot: MY_SLOTS[0],
			title: MY_SLOTS[0],
			body: m.notify_opened({
				cause: "Surf",
				checks: m.notify_checks_many({ count: 12 }),
			}),
			read: false,
			...more,
		};
		const ofRoom = notes.filter((n) => n.room === note.room);
		const oldest = ofRoom[MAX_NOTES - 1];
		s.notes = [note, ...notes.filter((n) => n !== oldest)];
		return out(note);
	}

	/** Adds a notification and sends it, like Rust's `note` event. */
	async function emitNote(more?: Partial<RoomNote>) {
		const note = addNote(more);
		await emit("note", note);
		return note;
	}

	const passwordLeft = (title: string, body: string) =>
		emitNote({ room: null, kind: "keyring", slot: null, title, body });

	/** The state of a slot that never connected, else undefined. */
	const never = (room: MockRoom, name: string) =>
		name === room.my_slots[0] ? s.neverConnected : undefined;

	const goalStatus = (i: number) =>
		i === 7 ? null : i === 5 || (i === 0 && s.goalDone) ? 30 : 20;

	/** Like Rust's `restart_logic`, but only slots without logic change. See `endRetry`. */
	function retryLogic() {
		if (s.logic && s.logic !== "Loading" && s.logic !== "Stuck")
			s.retrying = true;
	}

	/** Like Rust's choose_yaml, with `mockYaml` for the user and the helper. */
	function chooseYaml(name: string) {
		const mine = activeRoom()?.my_slots;
		const yamls = s.yamls ?? ["ok"];
		const found = (yamls.length > 1 ? yamls.shift() : yamls[0]) ?? "ok";
		if (!mine?.includes(name) || found === "gone") throw { kind: "NotRunning" };
		if (found === "cancel") return false;
		if (found !== "ok") throw { kind: "Refused", detail: found };
		s.yamlOptions = true;
		retryLogic();
		return true;
	}

	/** What Rust's `helper_command` says is missing, else logic. */
	function endRetry() {
		if (!s.retrying) return;
		s.retrying = false;
		const now = setup();
		const before = s.logic;
		if (!now) s.logic = "no_archipelago";
		else if (!now.chosen || now.helper !== "Ready") s.logic = "not_set_up";
		else if (!now.tracker) s.logic = "no_tracker";
		else if (!s.retryFails) s.logic = null;
		if (s.logic !== before) s.detail = null;
	}

	/** One of your slots, like Rust's slot_detail; the logic is its overview row's. */
	function slotDetail(room: MockRoom, name: string): SlotDetail | null {
		const i = room.slots.findIndex((x) => x.name === name);
		if (i < 0 || !room.my_slots.includes(name)) return null;
		const { game } = room.slots[i];
		if (never(room, name))
			return {
				name,
				game,
				logic: { kind: "Loading" },
				goal_status: null,
				options_from_yaml: false,
				uses_yaml: false,
				muted: s.muted?.[name] ?? false,
				items: [],
				missing: [],
				done: [],
			};
		const first = name === room.my_slots[0];
		const special = first || EVERY_SLOT.includes(s.logic) ? s.logic : null;
		const left = s.regions ? manyMissing(s.regions) : MISSING;
		// Some never come into logic, and are never done.
		const max = left.length - 6;
		const moved = Math.min(max, s.ticks * (i % 3));
		const missing = left.slice(moved);
		const done = Array.from({ length: i * 7 }, (_, n) => {
			const { region } = left[n % left.length];
			const name = `${region ?? "Sky Pillar"} - Hidden Item ${n + 1}`;
			return { id: 100_000 + n, name, region };
		}).concat(left.slice(0, moved));
		const inLogic =
			special === "Stuck"
				? 0
				: first
					? Math.min(max, missing.length, 5 + s.ticks)
					: 3;
		const logic: SlotLogic =
			special === "Loading" ||
			(special !== null && s.retrying) ||
			s.adding?.includes(name)
				? { kind: "Loading" }
				: special === null || special === "Stuck"
					? { kind: "Ready", detail: { in_logic: inLogic, goal: !first } }
					: {
							kind: "Unavailable",
							detail: { why: special, detail: s.detail || null },
						};
		const all = s.received?.[name] ?? [];
		const counts = new Map<string, ReceivedItem>();
		// The newest comes first, and is the one that says who and when.
		for (const [i, it] of all.entries()) {
			const newer = counts.get(it.name);
			counts.set(it.name, {
				...it,
				index: all.length - 1 - i,
				...newer,
				count: (newer?.count ?? 0) + 1,
				flags: (newer?.flags ?? 0) | it.flags,
			});
		}
		return {
			name,
			game,
			logic,
			goal_status: goalStatus(i),
			options_from_yaml:
				first && logic.kind === "Ready" && s.yamlOptions === true,
			uses_yaml: first && logic.kind !== "Loading" && s.yamlOptions === true,
			muted: s.muted?.[name] ?? false,
			items: [...counts.values()].sort(byName),
			// Without a ready logic Rust knows no region.
			missing: missing.map((x, j) => ({
				...x,
				...(logic.kind === "Ready"
					? { in_logic: j < inLogic }
					: { in_logic: null, region: null }),
			})),
			done: done
				.map((x) => (logic.kind === "Ready" ? x : { ...x, region: null }))
				.sort(byName),
		};
	}

	/** Like Rust's set_muted: the same checks and messages, then the save. No restart. */
	function setMuted(name: string, muted: boolean) {
		const room = activeRoom();
		if (!room) throw "no active room";
		if (!room.my_slots.includes(name)) throw `unknown slot ${name}`;
		if (s.setPrefsError) throw "mock: set_slot_muted failed";
		s.muted = { ...s.muted, [name]: muted };
		return null;
	}

	function overview(): Overview | null {
		const room = activeRoom();
		if (!room) return null;
		const now = Date.now();
		const chat = chatSlot(room);
		const unreadable = s.banner === "PasswordUnavailable";
		const keeper = room.slots.find(
			(x) => isSlotLock(x.game) && room.my_slots.includes(x.name),
		);
		const about = (h: HintRow) =>
			[h.receiving, h.finding].some(
				(n) => room.my_slots.includes(n) && !never(room, n),
			);
		return {
			room_id: room.id,
			room_name: room.name,
			runner: s.runner,
			seed_name: room.seed_name,
			banner: s.banner,
			notice: s.notice,
			closed: s.closed === true,
			chat_slot: chat,
			// Like Rust: an unreadable password connects nothing, so there are no rows.
			slots: (unreadable ? [] : room.slots).map((slot, i): SlotRow => {
				const mine = room.my_slots.includes(slot.name);
				const detail = slotDetail(room, slot.name);
				const total = detail
					? detail.done.length + detail.missing.length
					: 100 + i * 10;
				const checked =
					detail?.done.length ?? Math.min(total, i * 7 + s.ticks * (i % 3));
				const goal_status = goalStatus(i);
				const logic = isSlotLock(slot.game) ? null : (detail?.logic ?? null);
				const lock =
					keeper && LOCKS.includes(slot.name)
						? {
								by: keeper.name,
								open: (s.received?.[keeper.name] ?? []).some(
									(it) => it.name === unlockItem(slot.name),
								),
							}
						: null;
				const off = never(room, slot.name);
				return {
					name: slot.name,
					game: slot.game,
					mine,
					state:
						s.closed && (mine || !room.web_tracker)
							? { kind: "Closed" }
							: off
								? off === "Refused"
									? { kind: off, detail: ["InvalidSlot"] }
									: { kind: off }
								: s.chatDown && slot.name === chat
									? {
											kind: "Reconnecting",
											detail: { attempt: 1, retry_at: now + 3000 },
										}
									: room.web_tracker && !mine
										? {
												kind: "WebTracker",
												detail: { updated_at: now - 10_000 },
											}
										: i === 3
											? {
													kind: "Reconnecting",
													detail: { attempt: 2, retry_at: now + 5000 },
												}
											: i === 7
												? { kind: "Refused", detail: ["InvalidSlot"] }
												: { kind: "Connected" },
					checked,
					total,
					goal_status: off ? null : goal_status,
					last_sent: s.lastSent[slot.name] ?? null,
					last_item:
						detail?.items.toSorted((a, b) => b.index - a.index)[0] ?? null,
					logic,
					hint_points: mine
						? off
							? 0
							: (s.hintPoints?.[slot.name] ?? 0)
						: null,
					hint_cost: mine ? (off ? 0 : (HINT_COST[slot.name] ?? 1)) : null,
					lock,
					stuck:
						lock?.open !== false && isStuck(logic, goal_status, checked, total),
					// Each event says that the slot changed.
					revision: ++revision,
				};
			}),
			// Like Rust: unfound first, then by receiver, then by item.
			hints: (unreadable ? [] : (s.hints ?? []).filter(about)).sort(
				(a, b) =>
					Number(a.found) - Number(b.found) ||
					a.receiving.localeCompare(b.receiving) ||
					a.item.localeCompare(b.item),
			),
		};
	}

	/** Like Rust's request_hint: the same checks in the same order, errors as plain strings. */
	function requestHint(name: string, kind: unknown, target: string) {
		const room = activeRoom();
		if (!room) throw "NotConnected";
		if (!room.my_slots.includes(name)) throw "UnknownSlot";
		const row = overview()?.slots.find((r) => r.name === name);
		if (row?.state.kind !== "Connected") throw "NotConnected";
		const names = HINT_NAMES[row.game];
		const list = kind === "Location" ? names?.locations : names?.items;
		if (!list?.includes(target)) throw "UnknownName";
		const cost = row.hint_cost ?? 0;
		if ((row.hint_points ?? 0) < cost) throw "NotEnoughPoints";
		if (s.hintError === "throw") throw new Error("mock: request_hint failed");
		if (s.hintError) throw s.hintError;
		// Someone else's slot holds your item, or receives what sits at your location.
		const other =
			room.slots.find((x) => !room.my_slots.includes(x.name))?.name ?? name;
		const hint =
			kind === "Location"
				? hintRow(other, name, "Energy Tank", target)
				: hintRow(name, other, target, `Mock Check (${target})`);
		s.hints ??= [];
		// Like the server, an existing hint is free.
		if (
			s.hints.some(
				(h) =>
					h.receiving === hint.receiving &&
					h.finding === hint.finding &&
					h.item === hint.item &&
					h.location === hint.location,
			)
		)
			return null;
		s.hints.push(hint);
		s.hintPoints = { ...s.hintPoints, [name]: (row.hint_points ?? 0) - cost };
		return null;
	}

	/** `value` as the app gets it. */
	const out = <T>(value: T) =>
		s.longNames ? rename(value, LONG_NAMES) : value;

	async function handle(cmd: string, args: unknown): Promise<unknown> {
		calls.push({ cmd, args });
		return out(
			await answer(cmd, s.longNames ? rename(args, SHORT_NAMES) : args),
		);
	}

	async function answer(cmd: string, args: unknown): Promise<unknown> {
		const a = (args ?? {}) as Record<string, unknown>;
		switch (cmd) {
			case "list_rooms":
				return {
					rooms: s.rooms.map(
						({
							slots: _,
							web_tracker: _w,
							team: _t,
							known_slot: _k,
							...summary
						}) => summary,
					),
					active: s.active,
				};
			case "delete_room": {
				const i = s.rooms.findIndex((r) => r.id === a.id);
				const [room] = i >= 0 ? s.rooms.splice(i, 1) : [];
				if (s.active === a.id) s.active = null;
				if (room?.has_password && s.noKeyring)
					await passwordLeft(room.name, m.notify_password_left_deleted());
				return null;
			}
			case "probe_room": {
				if (a.password === "wrong") throw { kind: "WrongPassword" };
				if (a.slot === "nobody") throw { kind: "UnknownSlot" };
				// Re-probing a saved room, or its address, finds its own seed; slot `othseed` finds another one.
				// (Rust would probe with the saved password when none is typed; the mock keeps none.)
				const room = s.rooms.find(
					(r) => r.id === a.room_id || r.server === a.server,
				);
				const seed_name =
					a.slot === "othseed" ? "OTHER" : (room?.seed_name ?? PROBE.seed_name);
				return { ...PROBE, slots: [...SLOTS, ...s.morePlayers], seed_name };
			}
			case "get_room": {
				const room = s.rooms.find((r) => r.id === a.id);
				if (!room) throw `unknown room ${a.id}`;
				const edit: RoomEdit = { ...room };
				return edit;
			}
			case "update_room": {
				// Same checks and order as Rust's edit_room; any rejection changes nothing.
				const input = a.input as UpdateRoomInput;
				const room = s.rooms.find((r) => r.id === a.id);
				if (!room) throw { kind: "Other", detail: `unknown room ${a.id}` };
				if (!input.my_slots.length)
					throw { kind: "Other", detail: "no slot ticked" };
				if (!input.my_slots.every((m) => input.slots.some((x) => x.name === m)))
					throw { kind: "Other", detail: "ticked slot is not in the room" };
				if (input.seed_name !== room.seed_name) throw { kind: "SeedChanged" };
				const pw = input.password;
				if (pw.kind === "Set" && !pw.detail)
					throw { kind: "Other", detail: "empty password" };
				// Rust reads the old secret first, so no keyring fails any Set.
				if (pw.kind === "Set" && (s.noKeyring || pw.detail === "nokeyring"))
					throw { kind: "SecretStoreUnavailable" };
				const hadPassword = room.has_password;
				Object.assign(room, {
					name: input.name,
					server: input.server,
					has_password: pw.kind === "Keep" ? hadPassword : pw.kind === "Set",
					known_slot: input.known_slot,
					seed_name: input.seed_name,
					my_slots: input.my_slots,
					slots: input.slots,
					web_tracker: input.web_tracker ?? null,
					team: input.team ?? 0,
				});
				if (s.active === room.id) restart();
				if (pw.kind === "Clear" && hadPassword && s.noKeyring)
					await passwordLeft(room.name, m.notify_password_left_cleared());
				return null;
			}
			case "save_room": {
				const input = a.input as SaveRoomInput;
				// Same checks and order as Rust's add_room.
				if (!input.my_slots.length)
					throw { kind: "Other", detail: "no slot ticked" };
				if (input.password && (s.noKeyring || input.password === "nokeyring"))
					throw { kind: "SecretStoreUnavailable" };
				const id = `room-${s.nextId++}`;
				s.rooms.push({
					id,
					name: input.name,
					server: input.server,
					has_password: !!input.password,
					known_slot: input.known_slot,
					seed_name: input.seed_name,
					my_slots: input.my_slots,
					slots: input.slots,
					web_tracker: input.web_tracker ?? null,
					team: input.team ?? 0,
				});
				s.active = id;
				s.adding = input.my_slots;
				restart();
				return id;
			}
			case "activate_room":
				if (!s.rooms.some((r) => r.id === a.id)) throw `unknown room ${a.id}`; // a plain string, like Rust's
				s.active = a.id as string;
				if (!s.noKeyring && s.banner === "PasswordUnavailable") s.banner = null;
				restart();
				return null;
			case "reopen_room":
				if (s.reopenFails) throw "mock: could not open the room's page";
				s.closed = false;
				restart();
				return null;
			case "disconnect_room":
				s.active = null;
				s.banner = null;
				return null;
			case "get_overview":
				return overview();
			case "get_slot": {
				const room = activeRoom();
				return room ? slotDetail(room, String(a.name)) : null;
			}
			case "set_slot_muted":
				return setMuted(String(a.name), a.muted === true);
			case "get_chat":
				emittedId = s.chatNextId;
				return s.active ? s.chat : [];
			case "get_notes":
				return out(
					(s.notes ?? [])
						.filter((n) => n.room === s.active || n.room === null)
						.sort((a, b) => b.id - a.id),
				);
			case "read_notes": {
				if (s.readNotesError) throw "could not save the notifications";
				const ids = a.ids as number[];
				for (const n of s.notes ?? []) if (ids.includes(n.id)) n.read = true;
				return null;
			}
			case "send_chat": {
				// Errors are plain strings, as Rust serialises SayError.
				const room = activeRoom();
				if (!room) throw "NotConnected";
				const t = String(a.text ?? "").trim();
				// `\p{Cc}` is what Rust `char::is_control` tests.
				if (!t || /\p{Cc}/u.test(t) || [...t].length > 2000) throw "Invalid";
				const row = overview()?.slots.find((r) => r.name === a.slot);
				if (!row?.mine || row.state.kind !== "Connected") throw "NotConnected";
				addChat(plain("Chat", `${row.name}: ${t}`));
				// A bare !hint answers like MultiServer.py, without listing the hints.
				const answer =
					t === "!hint"
						? `A hint costs ${row.hint_cost} points. You have ${row.hint_points} points.`
						: `Mock reply to ${t}`;
				if (t.startsWith("!"))
					addChat(plain("CommandResult", answer), row.name);
				return null;
			}
			case "get_hint_names": {
				const room = activeRoom();
				const slot = room?.slots.find((x) => x.name === a.name);
				if (!room || !slot || !room.my_slots.includes(slot.name)) return null;
				if (never(room, slot.name)) return { items: [], locations: [] };
				return HINT_NAMES[slot.game] ?? { items: [], locations: [] };
			}
			case "request_hint":
				return requestHint(String(a.name), a.kind, String(a.target));
			case "resolve_room_page": {
				const url = String(a.url ?? "");
				if (!url.startsWith("https://")) throw "InvalidUrl";
				if (url.includes("notfound")) throw "NotFound";
				if (url.includes("offline")) throw "Unreachable";
				if (url.includes("noport"))
					return { web_tracker: MOCK_TRACKER, server: null };
				const page: RoomPage = url.includes("/tracker/")
					? { web_tracker: { ...MOCK_TRACKER, room_id: null }, server: null }
					: { web_tracker: MOCK_TRACKER, server: "archipelago.gg:38282" };
				return page;
			}
			case "set_locale":
				if (s.localeError) throw "mock: set_locale failed";
				return null;
			case "get_logic_setup":
				return setup();
			case "choose_archipelago":
				if (s.setupError) throw { kind: "NotArchipelago" };
				s.setup = { ...(setup() ?? FOUND_SETUP), chosen: true };
				retryLogic();
				return s.setup;
			case "set_up_helper": {
				const shown = setup();
				if (!shown || shown.path !== a.path) throw { kind: "Changed" };
				if (s.setupError)
					throw {
						kind: "WriteFailed",
						detail: "Permission denied (os error 13)",
					};
				s.setup = { ...shown, chosen: true, helper: "Ready" };
				retryLogic();
				return s.setup;
			}
			case "retry_logic":
				retryLogic();
				return null;
			case "choose_slot_yaml":
				return chooseYaml(String(a.name));
			case "get_notify_types":
				if (s.getPrefsError) throw `mock: ${cmd} failed`;
				return (
					s.notifyTypes ?? {
						unlocked: true,
						unstuck: true,
						hint: true,
						goal_achievable: true,
						goal_reached: true,
					}
				);
			case "set_notify_types":
				if (s.setPrefsError) throw `mock: ${cmd} failed`;
				s.notifyTypes = a.types as NotifyTypes;
				return null;
			case "get_system_notes":
				return s.systemNotes ?? false;
			case "set_system_notes":
				if (s.setPrefsError) throw `mock: ${cmd} failed`;
				s.systemNotes = a.on as boolean;
				return null;
			default:
				throw new Error(`mock ipc: unknown command ${cmd}`);
		}
	}

	return {
		calls,
		handle,
		overview: () => out(overview()),
		/** Advances the counts, sends one item and returns the active room's overview. */
		tick() {
			s.ticks++;
			endRetry();
			// Never the slot whose connection is refused.
			const loaded = s.adding?.find((n) => n !== NAMES[7]);
			s.adding = s.adding?.filter((n) => n !== loaded);
			const room = activeRoom();
			if (room && s.banner !== "PasswordUnavailable") {
				// Every third send is a self-find.
				const from = room.slots[s.ticks % room.slots.length].name;
				const to =
					s.ticks % 3 === 0
						? from
						: room.slots[(s.ticks + 1) % room.slots.length].name;
				addChat(itemSend(from, to, "Rupee", 0, `Check ${s.ticks}`));
				const time = Date.now();
				s.lastSent[from] = time;
				s.received = {
					...s.received,
					[to]: [
						{ name: "Rupee", sender: from, flags: 0, time },
						...(s.received?.[to] ?? []),
					],
				};
			}
			return out(overview());
		},
		/** Emits the chat lines added since the last emit, like Rust's `chat` event. */
		async emitChat() {
			const lines = s.active ? s.chat.filter((e) => e.id >= emittedId) : [];
			emittedId = s.chatNextId;
			if (lines.length)
				await emit("chat", { runner: s.runner, lines: out(lines) });
		},
		addNote,
		emitNote,
		restart,
		/** The user installs Universal Tracker. */
		installTracker() {
			const now = setup();
			if (now)
				s.setup = {
					...now,
					tracker: true,
					apworlds: (now.apworlds ?? 0) + 1,
				};
		},
		async emitTick() {
			const o = this.tick();
			if (o) await emit("overview", o);
			await this.emitChat();
		},
	};
}

/** The commands after which Rust loads the logic again. */
const LOADS_LOGIC = [
	"retry_logic",
	"choose_archipelago",
	"set_up_helper",
	"choose_slot_yaml",
];
const STORAGE_KEY = "amethyst-mock-ipc";

/** The state saved before a reload, or before opening a URL without `mock*` params; opening one with
 * them starts fresh. A page opened directly keeps them in its URL, hence the reload check. */
function loadState(params: URLSearchParams): MockState | undefined {
	const [nav] = performance.getEntriesByType(
		"navigation",
	) as PerformanceNavigationTiming[];
	if (
		nav?.type !== "reload" &&
		[...params.keys()].some((k) => k.startsWith("mock"))
	)
		return undefined;
	try {
		return (
			JSON.parse(sessionStorage.getItem(STORAGE_KEY) ?? "null") ?? undefined
		);
	} catch {
		return undefined;
	}
}

export function installMockIpc() {
	const params = new URLSearchParams(location.search);
	const state = loadState(params) ?? seedMock(params);
	const mock = createMock(params, state);
	const save = () => {
		try {
			sessionStorage.setItem(STORAGE_KEY, JSON.stringify(state));
		} catch {
			// Storage unavailable: state just doesn't survive a reload.
		}
	};
	mockIPC(
		async (cmd, args) => {
			try {
				const res = await mock.handle(cmd, args);
				if (cmd === "send_chat") void mock.emitChat();
				// Like Rust: no event without a room.
				const o = LOADS_LOGIC.includes(cmd) && mock.overview();
				if (o) void emit("overview", o);
				return res;
			} finally {
				save();
			}
		},
		{ shouldMockEvents: true },
	);
	Object.assign(window, {
		__mockIpcCalls: mock.calls,
		/** Restarts the active room in place, like Rust's automatic port refresh. */
		__mockRestart: mock.restart,
		/** Universal Tracker appears in the worlds folder. */
		__mockInstallTracker: mock.installTracker,
		/** One tick now, without waiting for the 2 s interval: e2e tests use it. */
		__mockTick: () => mock.emitTick(),
		/** A new notification now: see `addNote`. */
		__mockNote: (more?: Partial<RoomNote>) => {
			const sent = mock.emitNote(more);
			save();
			return sent;
		},
	});
	if (params.get("mockTicks") !== "0") setInterval(() => mock.emitTick(), 2000);
}
