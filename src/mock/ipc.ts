// Mocked Tauri backend for `pnpm dev:mock` and Playwright. Loaded only through a dynamic import
// in main.tsx when VITE_MOCK_IPC === "1", so it never ships in the production build.
// https://v2.tauri.app/develop/tests/mocking/
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import type {
	ChatEntry,
	ChatLine,
	ChatPart,
	HintNames,
	HintRow,
	ItemButton,
	LogicSetup,
	NotifyTypes,
	Overview,
	PackChoice,
	PackInfo,
	ProbeSlot,
	RoomEdit,
	RoomPage,
	RoomProbe,
	RoomSummary,
	SaveRoomInput,
	SlotDetail,
	SlotLogic,
	SlotRow,
	UpdateRoomInput,
	WebTracker,
} from "../ipc.ts";
import {
	type MockPackState,
	mockClickItem,
	mockClickSection,
	mockPackImage,
	mockPackState,
	mockPackUi,
	mockPushHint,
	mockResetOverrides,
	seedPack,
} from "./pack.ts";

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

export type MockState = {
	rooms: MockRoom[];
	active: string | null;
	noKeyring: boolean;
	banner: Overview["banner"];
	notice: Overview["notice"];
	ticks: number;
	nextId: number;
	/** The chat slot is reconnecting: send_chat fails. */
	chatDown: boolean;
	chat: ChatEntry[];
	chatNextId: number;
	/** `Overview.runner`: bumped by every restart, which empties the chat and restarts its ids. */
	runner: number;
	/** Unix ms of each slot's last item send. */
	lastSent: Record<string, number>;
	/** `mockLogic`: the first of your slots' logic. */
	logic: "Loading" | "Failed" | "ManyErrors" | "NoPackLoaded" | "Stuck" | null;
	/** `mockSetPackError`: set_slot_pack fails. */
	setPackError?: boolean;
	/** `mockSetPrefsError`: set_slot_muted, set_slot_goal and set_notify_types fail. */
	setPrefsError?: boolean;
	/** `mockGetPrefsError`: get_notify_types fails. */
	getPrefsError?: boolean;
	/** `mockLocaleError`: set_locale fails. */
	localeError?: boolean;
	/** `mockHintError`: request_hint fails with this HintError, or throws (`throw`). */
	hintError?: string | null;
	/** Saved pack choices by slot name; absent means Auto. */
	choices: Record<string, PackChoice>;
	/** Silenced slots and picked goals by slot name; absent in state saved before they existed. */
	prefs?: Record<string, { muted?: boolean; goal?: string | null }>;
	/** Which types of notification are on; absent means all. */
	notifyTypes?: NotifyTypes;
	/** The invented pack's state (src/mock/pack.ts); absent in state saved before it existed. */
	pack?: MockPackState;
	/** Hints about your slots, unsorted; absent in state saved before they existed. */
	hints?: HintRow[];
	/** Your slots' hint points by name. */
	hintPoints?: Record<string, number>;
	/** The user's Archipelago, null when none is found; absent in state saved before it existed. */
	setup?: LogicSetup | null;
	/** `mockSetup=error`: choose_archipelago and set_up_helper fail. */
	setupError?: boolean;
};

const READY_SETUP: LogicSetup = {
	path: "/home/player/Applications/Archipelago_0.6.8_linux-x86_64.AppImage",
	version: "0.6.8",
	chosen: true,
	worlds: "/home/player/.local/share/Archipelago/worlds",
	helper: "Ready",
	tracker: true,
};
const FOUND_SETUP: LogicSetup = {
	...READY_SETUP,
	chosen: false,
	helper: "Missing",
	tracker: false,
};
/** By `mockSetup`. */
const SETUPS: Record<string, LogicSetup | null> = {
	none: null,
	found: FOUND_SETUP,
	outdated: { ...READY_SETUP, helper: "Outdated" },
	no_tracker: { ...READY_SETUP, tracker: false },
	ready: READY_SETUP,
	error: FOUND_SETUP,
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

// Like pack/catalog.rs: `ap` variants only, in manifest order.
const PACKS: PackInfo[] = [
	{
		uid: "ap_emerald",
		name: "Pokémon Emerald AP Tracker",
		game_name: "Pokémon Emerald",
		version: "2.1.1",
		variants: [
			{ uid: "standard", display_name: "Map Tracker (Horizontal)" },
			{ uid: "v_vertical", display_name: "Map Tracker (Vertical)" },
			{ uid: "var_items_only", display_name: "Item Tracker" },
		],
	},
	{
		uid: "pokemon_platinum_ap",
		name: "Pokemon Platinum Archipelago",
		game_name: "Pokemon Platinum",
		version: "2.2.1",
		variants: [
			{ uid: "standard", display_name: "Map Tracker (Horizontal)" },
			{ uid: "var_vertical", display_name: "Map Tracker (Vertical)" },
		],
	},
];
const PACK_DIRS = ["/home/player/PopTracker/packs"];
const LOAD_ERROR =
	"scripts/logic.lua:42: attempt to index a nil value (global 'SLOT_DATA')";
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
/** A slot's missing locations, sorted by name like Rust. */
const MISSING = PLACES.flatMap((place, i) =>
	[1, 2, 3].map((n) => ({
		id: 1000 + i * 10 + n,
		name: `${place} - Item ${n}`,
	})),
);
const NOT_NORMAL: SlotDetail["missing"][number]["level"][] = [
	null,
	"None",
	"Partial",
	"Inspect",
	"SequenceBreak",
	"Cleared",
];
const ITEMS: Record<string, SlotDetail["items"]> = {
	"Pokemon Emerald": [
		{ name: "Acro Bike", count: 1 },
		{ name: "Potion", count: 4 },
		{ name: "Stone Badge", count: 1 },
		{ name: "Surf", count: 1 },
	],
	"A Link to the Past": [
		{ name: "Bow", count: 1 },
		{ name: "Progressive Sword", count: 2 },
		{ name: "Rupees (20)", count: 3 },
	],
};
/** Each game's goal location known without a pick (Rust reads it from `slot_data`). */
const KNOWN_GOAL: Record<string, string> = {
	"Pokemon Emerald": "Ever Grande City - Champion Wallace",
};
/** What one hint costs each of your slots (Rust derives it from the room's % and the slot's total). */
const HINT_COST: Record<string, number> = { Gravi_Emerald: 5, Gravi_Zelda: 6 };
const HINT_POINTS: Record<string, number> = {
	Gravi_Emerald: 12,
	Gravi_Zelda: 2,
};
/** Hint autocomplete per game, sorted like Rust; your Emerald slot's locations are its goal and its MISSING. */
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
		locations: [KNOWN_GOAL["Pokemon Emerald"], ...MISSING.map((x) => x.name)],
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
};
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

// Like pack/mod.rs normalize_game_name: "Pokémon Emerald" matches "Pokemon Emerald".
const norm = (g: string) =>
	g.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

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

/**
 * Mock state seeded from `?mockRooms=N&mockActive=1` (room-1 is the active one).
 * `mockNoKeyring=1` makes deleting a password room, or clearing its password, report an
 * unavailable keyring, and saving any password give SecretStoreUnavailable (like Rust).
 * Password "nokeyring" (save_room, update_room Set) gives SecretStoreUnavailable too.
 * update_room on the active room restarts it like Rust: a new `runner`, an empty chat, ids from 0.
 * probe_room for slot `othseed` finds seed "OTHER" (update_room then gives SeedChanged).
 * `mockKnownSlot=othseed` seeds rooms with that known slot, so the edit screen's re-probe finds OTHER.
 * `mockBanner=PasswordRejected|PasswordUnavailable|WebTrackerUnavailable` sets the active room's banner.
 * `mockWebTracker=1`: rooms are hosted and other players' rows show the WebTracker state.
 * `mockRoomId=<id>` sets their tracker's room_id; `notfound`, `offline` and `noport` make resolve_room_page
 * fail or find no port, `none` gives a /tracker/ link (no room_id).
 * `mockChatDown=1`: the chat slot is reconnecting, so send_chat gives NotConnected.
 * `mockPortChanged=1`: the overview carries the "port changed" notice (archipelago.gg:38282).
 * Logic: your Pokemon Emerald slot auto-matches a pack and is Ready (in_logic grows with ticks),
 * your other games have none (NoPack); others' rows have no logic. `mockLogic=Loading|Failed`
 * sets your first slot's logic; `ManyErrors` makes it Ready with 143 errors (20 listed), and
 * `NoPackLoaded` makes its pack load but map nothing (NoPack with a pack), and `Stuck` makes it Ready
 * with 0 in logic for good (a stuck slot).
 * Hints: SEED_HINTS about your slots (`mockHints=0`: none); Gravi_Emerald has 12 hint points and pays
 * 5 per hint, Gravi_Zelda 2 and 6. request_hint checks like Rust, then adds an unfound hint (Item:
 * received by the slot; Location: found by the slot there) and takes the cost.
 * `mockHintError=<HintError>` makes request_hint fail with it once its checks pass (no hint, no
 * points spent); `mockHintError=throw` makes it throw instead.
 * set_slot_pack saves a choice and restarts the room; `mockSetPackError=1` makes it fail.
 * set_slot_muted and set_slot_goal save without a restart; `mockSetPrefsError=1` makes both fail once
 * their checks pass. Gravi_Emerald's goal is known (out of logic), Gravi_Zelda's is not.
 * set_notify_types saves which types of notification are on (all at first) and fails with
 * `mockSetPrefsError=1` too; `mockGetPrefsError=1` makes get_notify_types fail.
 * `mockLocaleError=1` makes set_locale fail.
 * `mockSetup=none|found|outdated|no_tracker|ready|error` (ready by default): the user's Archipelago.
 * `found` is only proposed, with no helper and no Universal Tracker. choose_archipelago picks the
 * one shown, or the usual one with `none`; `error` is `found`, but it refuses the file and
 * set_up_helper can't write.
 */
export function seedMock(params: URLSearchParams): MockState {
	const webTracker = params.get("mockWebTracker") === "1";
	const roomId = params.get("mockRoomId") ?? MOCK_TRACKER.room_id;
	const tracker = {
		...MOCK_TRACKER,
		room_id: roomId === "none" ? null : roomId,
	};
	const rooms: MockRoom[] = Array.from(
		{ length: Number(params.get("mockRooms") ?? 0) },
		(_, i) => ({
			id: `room-${i + 1}`,
			name: `Room ${i + 1}`,
			server: `archipelago.gg:3828${i}`,
			has_password: i % 2 === 0,
			known_slot: params.get("mockKnownSlot") ?? MY_SLOTS[0],
			seed_name: `SEED${i + 1}`,
			my_slots: MY_SLOTS,
			slots: SLOTS,
			web_tracker: webTracker ? tracker : null,
			team: 0,
		}),
	);
	const banner = params.get("mockBanner") as Overview["banner"];
	const now = Date.now();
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
		chat: SEED_CHAT.map((line, i) => ({
			id: i,
			time: now - (SEED_CHAT.length - i) * 60_000,
			line,
		})),
		chatNextId: SEED_CHAT.length,
		runner: 1,
		lastSent: {},
		logic: [
			"Loading",
			"Failed",
			"ManyErrors",
			"NoPackLoaded",
			"Stuck",
		].includes(params.get("mockLogic") ?? "")
			? (params.get("mockLogic") as MockState["logic"])
			: null,
		setPackError: params.get("mockSetPackError") === "1",
		setPrefsError: params.get("mockSetPrefsError") === "1",
		getPrefsError: params.get("mockGetPrefsError") === "1",
		localeError: params.get("mockLocaleError") === "1",
		hintError: params.get("mockHintError"),
		choices: {},
		pack: seedPack(),
		hints:
			params.get("mockHints") === "0" ? [] : SEED_HINTS.map((h) => ({ ...h })),
		hintPoints: { ...HINT_POINTS },
		setup: SETUPS[params.get("mockSetup") ?? "ready"],
		setupError: params.get("mockSetup") === "error",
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

	const setup = () => (s.setup === undefined ? READY_SETUP : s.setup);
	const activeRoom = () => s.rooms.find((r) => r.id === s.active);

	/** Like a new Rust runner: a new id, an empty chat buffer whose ids start at 0. */
	function restart() {
		s.runner++;
		s.chat = [];
		s.chatNextId = 0;
		emittedId = 0;
	}

	/** Like Rust: your first slot in room order; none when nothing connects. */
	function chatSlot(room: MockRoom): string | null {
		if (s.banner === "PasswordUnavailable") return null;
		return room.slots.find((x) => room.my_slots.includes(x.name))?.name ?? null;
	}

	function addChat(line: ChatLine) {
		s.chat.push({ id: s.chatNextId++, time: Date.now(), line });
		if (s.chat.length > 500) s.chat.shift();
	}

	/** The pack a slot runs: its choice, else the one matched to its game. */
	function packOf(name: string, game: string) {
		const choice = s.choices?.[name] ?? { kind: "Auto" };
		if (choice.kind === "None") return { choice, pack: null };
		const info =
			choice.kind === "Pack"
				? PACKS.find((p) => p.uid === choice.detail.uid)
				: PACKS.find((p) => norm(p.game_name) === norm(game));
		if (!info) return { choice, pack: null };
		const variant =
			choice.kind === "Pack" ? choice.detail.variant : info.variants[0].uid;
		const { uid, name: packName, version } = info;
		return { choice, pack: { uid, name: packName, version, variant } };
	}

	/** One of your slots, like Rust's slot_detail; the logic is its overview row's. */
	function slotDetail(room: MockRoom, name: string): SlotDetail | null {
		const i = room.slots.findIndex((x) => x.name === name);
		if (i < 0 || !room.my_slots.includes(name)) return null;
		const { game } = room.slots[i];
		const { choice, pack } = packOf(name, game);
		const first = name === room.my_slots[0];
		const inLogic =
			first && s.logic === "Stuck"
				? 0
				: Math.min(MISSING.length - NOT_NORMAL.length, 5 + s.ticks);
		const failed = pack && first && s.logic === "Failed";
		const many = pack && first && s.logic === "ManyErrors";
		// Like Rust: the first 20 distinct messages, the total in the logic. One repeat anyway,
		// so the page can't rely on them being distinct.
		const errors = failed
			? [LOAD_ERROR]
			: many
				? Array.from({ length: 20 }, (_, k) =>
						k === 19
							? "scripts/items.lua:1: error 0"
							: `scripts/items.lua:1: error ${k}`,
					)
				: pack
					? ["AutoTracker:AddMemoryWatch is not supported"]
					: [];
		const logic: SlotLogic = !pack
			? { kind: "NoPack", detail: { errors: 0 } }
			: first && s.logic === "NoPackLoaded"
				? { kind: "NoPack", detail: { errors: errors.length } }
				: first && s.logic === "Loading"
					? { kind: "Loading" }
					: failed
						? { kind: "Failed", detail: LOAD_ERROR }
						: {
								kind: "Ready",
								detail: {
									in_logic: inLogic,
									pack: pack.name,
									errors: many ? 143 : errors.length,
								},
							};
		// Levels only once the pack has evaluated: the first `inLogic` are Normal, then every other level.
		const missing = MISSING.map((x, j) => ({
			...x,
			level:
				logic.kind !== "Ready"
					? null
					: j < inLogic
						? ("Normal" as const)
						: NOT_NORMAL[(j - inLogic) % NOT_NORMAL.length],
		}));
		const prefs = s.prefs?.[name];
		const goal = prefs?.goal ?? KNOWN_GOAL[game];
		return {
			name,
			game,
			logic,
			pack,
			choice,
			muted: prefs?.muted ?? false,
			goal: goal
				? {
						location: goal,
						picked: !!prefs?.goal,
						level:
							logic.kind === "Ready" && goal === KNOWN_GOAL[game]
								? "None"
								: (missing.find((x) => x.name === goal)?.level ?? null),
					}
				: null,
			pack_dirs: PACK_DIRS,
			errors,
			items: ITEMS[game] ?? [],
			missing,
		};
	}

	/** Like Rust's set_muted and set_goal: the same checks and messages, then the save. No restart. */
	function setPrefs(
		cmd: string,
		name: string,
		change: { muted: boolean } | { goal: string | null },
	) {
		const room = activeRoom();
		if (!room) throw "no active room";
		const slot = room.slots.find((x) => x.name === name);
		if (!slot || !room.my_slots.includes(name)) throw `unknown slot ${name}`;
		if ("goal" in change && change.goal !== null) {
			// An unreadable password connects nothing, so no name is loaded.
			const names = HINT_NAMES[slot.game];
			if (!names || s.banner === "PasswordUnavailable")
				throw `the location names of ${name} are not loaded yet`;
			if (!names.locations.includes(change.goal))
				throw `unknown location ${change.goal}`;
		}
		if (s.setPrefsError) throw `mock: ${cmd} failed`;
		s.prefs = { ...s.prefs, [name]: { ...s.prefs?.[name], ...change } };
		return null;
	}

	/** Like Rust's pack commands: null until the pack is Ready or NoPack (it has no report yet).
	 * ponytail: one pack state shared by every slot running a pack; per slot if a test needs two. */
	function packStateOf(name: string): MockPackState | null {
		const room = activeRoom();
		if (!room) throw "no active room";
		const d = slotDetail(room, name);
		if (!d) throw "not one of your slots";
		if (!d.pack) throw "no pack";
		if (d.logic.kind !== "Ready" && d.logic.kind !== "NoPack") return null;
		s.pack ??= seedPack();
		return s.pack;
	}

	function overview(): Overview | null {
		const room = activeRoom();
		if (!room) return null;
		const now = Date.now();
		const chat = chatSlot(room);
		const unreadable = s.banner === "PasswordUnavailable";
		const about = (h: HintRow) =>
			room.my_slots.includes(h.receiving) || room.my_slots.includes(h.finding);
		return {
			room_id: room.id,
			runner: s.runner,
			seed_name: room.seed_name,
			banner: s.banner,
			notice: s.notice,
			chat_slot: chat,
			// Like Rust: an unreadable password connects nothing, so there are no rows.
			slots: (unreadable ? [] : room.slots).map((slot, i): SlotRow => {
				const mine = room.my_slots.includes(slot.name);
				const total = 100 + i * 10;
				const checked = Math.min(total, i * 7 + s.ticks * (i % 3));
				const goal_status = i === 7 ? null : i === 5 ? 30 : 20;
				const logic = mine
					? (slotDetail(room, slot.name)?.logic ?? null)
					: null;
				return {
					name: slot.name,
					game: slot.game,
					mine,
					state:
						s.chatDown && slot.name === chat
							? {
									kind: "Reconnecting",
									detail: { attempt: 1, retry_at: now + 3000 },
								}
							: room.web_tracker && !mine
								? { kind: "WebTracker", detail: { updated_at: now - 10_000 } }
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
					goal_status,
					last_sent: s.lastSent[slot.name] ?? null,
					logic,
					hint_points: mine ? (s.hintPoints?.[slot.name] ?? 0) : null,
					hint_cost: mine ? (HINT_COST[slot.name] ?? 1) : null,
					stuck: isStuck(logic, goal_status, checked, total),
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

	async function handle(cmd: string, args: unknown): Promise<unknown> {
		calls.push({ cmd, args });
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
				const hadPassword = i >= 0 && s.rooms[i].has_password;
				if (i >= 0) s.rooms.splice(i, 1);
				if (s.active === a.id) s.active = null;
				return { keyring_unavailable: s.noKeyring && hadPassword };
			}
			case "probe_room": {
				if (a.password === "wrong") throw { kind: "WrongPassword" };
				if (a.slot === "nobody") throw { kind: "UnknownSlot" };
				// Re-probing a saved room finds its own seed; slot `othseed` finds another one.
				// (Rust would probe with the saved password when none is typed; the mock keeps none.)
				const room = s.rooms.find((r) => r.id === a.room_id);
				const seed_name =
					a.slot === "othseed" ? "OTHER" : (room?.seed_name ?? PROBE.seed_name);
				return { ...PROBE, seed_name };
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
				return {
					keyring_unavailable:
						pw.kind === "Clear" && hadPassword && s.noKeyring,
				};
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
				return id;
			}
			case "activate_room":
				if (!s.rooms.some((r) => r.id === a.id)) throw `unknown room ${a.id}`; // a plain string, like Rust's
				s.active = a.id as string;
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
			case "list_packs":
				return PACKS;
			case "set_slot_pack": {
				const room = activeRoom();
				const name = String(a.name);
				if (!room || !slotDetail(room, name)) throw `unknown slot ${name}`;
				if (s.setPackError) throw "mock: set_slot_pack failed";
				s.choices = { ...s.choices, [name]: a.choice as PackChoice };
				restart();
				return null;
			}
			case "set_slot_muted":
				return setPrefs(cmd, String(a.name), { muted: a.muted === true });
			case "set_slot_goal":
				return setPrefs(cmd, String(a.name), {
					goal: a.location as string | null,
				});
			case "get_pack_ui": {
				const st = packStateOf(String(a.name));
				return st && mockPackUi(st);
			}
			case "get_pack_state": {
				const st = packStateOf(String(a.name));
				return st && st.rev !== a.since ? mockPackState(st) : null;
			}
			case "click_item": {
				const st = packStateOf(String(a.name));
				if (st) mockClickItem(st, String(a.code), a.button as ItemButton);
				return null;
			}
			case "click_section": {
				const st = packStateOf(String(a.name));
				if (st)
					mockClickSection(
						st,
						String(a.location),
						Number(a.section),
						a.button as "Left" | "Right",
					);
				return null;
			}
			case "reset_overrides": {
				const st = packStateOf(String(a.name));
				if (st) mockResetOverrides(st);
				return null;
			}
			case "get_chat":
				emittedId = s.chatNextId;
				return s.active ? s.chat : [];
			case "send_chat": {
				// Errors are plain strings, as Rust serialises SayError.
				const room = activeRoom();
				if (!room) throw "NotConnected";
				const t = String(a.text ?? "").trim();
				// `\p{Cc}` is what Rust `char::is_control` tests.
				if (!t || /\p{Cc}/u.test(t) || [...t].length > 2000) throw "Invalid";
				const slot = chatSlot(room);
				if (!slot || s.chatDown) throw "NotConnected";
				addChat(plain("Chat", `${slot}: ${t}`));
				if (t.startsWith("!"))
					addChat(plain("CommandResult", `Mock reply to ${t}`));
				return null;
			}
			case "get_hint_names": {
				const room = activeRoom();
				const slot = room?.slots.find((x) => x.name === a.name);
				if (!room || !slot || !room.my_slots.includes(slot.name)) return null;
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
				return s.setup;
			}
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
			default:
				throw new Error(`mock ipc: unknown command ${cmd}`);
		}
	}

	return {
		calls,
		handle,
		/** Advances the counts, adds one ItemSend and returns the active room's overview. */
		tick() {
			s.ticks++;
			const room = activeRoom();
			if (room && s.banner !== "PasswordUnavailable") {
				// Every third send is a self-find.
				const from = room.slots[s.ticks % room.slots.length].name;
				const to =
					s.ticks % 3 === 0
						? from
						: room.slots[(s.ticks + 1) % room.slots.length].name;
				addChat(itemSend(from, to, "Rupee", 0, `Check ${s.ticks}`));
				s.lastSent[from] = Date.now();
			}
			return overview();
		},
		/** Emits the chat lines added since the last emit, like Rust's `chat` event. */
		async emitChat() {
			const lines = s.active ? s.chat.filter((e) => e.id >= emittedId) : [];
			emittedId = s.chatNextId;
			if (lines.length) await emit("chat", { runner: s.runner, lines });
		},
		restart,
		/** The user installs Universal Tracker. */
		installTracker() {
			const now = setup();
			if (now) s.setup = { ...now, tracker: true };
		},
		/** Like `Tracker:UiHint`: appends a hint to the pack state. */
		hint(name: string, value: string) {
			s.pack ??= seedPack();
			mockPushHint(s.pack, name, value);
		},
		/** The ruins' vault becomes reachable (src/mock/pack.ts). Only explicit ticks do it, so
		 * tests see the pin before and after. */
		reach() {
			s.pack ??= seedPack();
			if (!s.pack.reached) {
				s.pack.reached = true;
				s.pack.rev++;
			}
		},
		async emitTick() {
			const o = this.tick();
			if (o) await emit("overview", o);
			await this.emitChat();
		},
	};
}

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
	mockIPC(
		async (cmd, args) => {
			try {
				const res = await mock.handle(cmd, args);
				if (cmd === "send_chat") void mock.emitChat();
				return res;
			} finally {
				try {
					sessionStorage.setItem(STORAGE_KEY, JSON.stringify(state));
				} catch {
					// Storage unavailable: state just doesn't survive a reload.
				}
			}
		},
		{ shouldMockEvents: true },
	);
	// Pack images are data URIs from src/mock/pack.ts (mockIPC leaves convertFileSrc unset).
	Object.assign(
		(window as unknown as { __TAURI_INTERNALS__: object }).__TAURI_INTERNALS__,
		{
			convertFileSrc: (path: string, protocol = "asset") =>
				protocol === "pack"
					? mockPackImage(path)
					: `${protocol}://localhost/${encodeURIComponent(path)}`,
		},
	);
	Object.assign(window, {
		__mockIpcCalls: mock.calls,
		/** Restarts the active room in place, like Rust's automatic port refresh. */
		__mockRestart: mock.restart,
		/** Universal Tracker appears in the worlds folder. */
		__mockInstallTracker: mock.installTracker,
		/** One tick now, without waiting for the 2 s interval: e2e tests use it. It also makes a
		 * mock pack location reachable. */
		__mockTick: () => {
			mock.reach();
			return mock.emitTick();
		},
		/** Pushes a `Tracker:UiHint` (ActivateTab, Zoom, Pan, reset) into the pack state. */
		__mockHint: (name: string, value: string) => mock.hint(name, value),
	});
	setInterval(() => mock.emitTick(), 2000);
}
