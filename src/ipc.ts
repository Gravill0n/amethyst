// IPC contract with the Rust side (src-tauri/src/{rooms,room}.rs, ap/slot.rs).
// Fields are snake_case and enums are serde-tagged `{kind, detail}`, exactly as Rust serialises them.
// Commands: https://v2.tauri.app/develop/calling-rust/  Events: https://v2.tauri.app/develop/calling-frontend/
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { z } from "zod";

// Strict: the UI must never receive a password.
export const RoomSummary = z.strictObject({
	id: z.string(),
	name: z.string(),
	server: z.string(),
	has_password: z.boolean(),
	seed_name: z.string(),
	my_slots: z.array(z.string()),
});
export type RoomSummary = z.infer<typeof RoomSummary>;

export const RoomsState = z.object({
	rooms: z.array(RoomSummary),
	active: z.string().nullable(),
});
export type RoomsState = z.infer<typeof RoomsState>;

export const ProbeSlot = z.object({
	slot: z.int(),
	name: z.string(),
	game: z.string(),
});
export type ProbeSlot = z.infer<typeof ProbeSlot>;

export const RoomProbe = z.object({
	seed_name: z.string(),
	team: z.int(),
	slots: z.array(ProbeSlot),
});
export type RoomProbe = z.infer<typeof RoomProbe>;

export const ProbeError = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("WrongPassword") }),
	z.object({ kind: z.literal("UnknownSlot") }),
	z.object({ kind: z.literal("Unreachable") }),
	z.object({ kind: z.literal("Other"), detail: z.string() }),
]);
export type ProbeError = z.infer<typeof ProbeError>;

export const SaveError = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("SecretStoreUnavailable") }),
	/** update_room: the re-probed seed differs from the saved one. */
	z.object({ kind: z.literal("SeedChanged") }),
	z.object({ kind: z.literal("Other"), detail: z.string() }),
]);
export type SaveError = z.infer<typeof SaveError>;

/** The user's Archipelago and what it still needs for logic (archipelago.rs `Setup`). */
export const LogicSetup = z.object({
	path: z.string(),
	version: z.string().nullable(),
	/** False: it was only found. Nothing runs it before `setUpHelper` or `chooseArchipelago`. */
	chosen: z.boolean(),
	/** Its folder for added apworlds, where `setUpHelper` writes. */
	worlds: z.string(),
	helper: z.enum(["Missing", "Outdated", "Ready"]),
	/** Universal Tracker is installed. */
	tracker: z.boolean(),
	/** How many apworlds are in `worlds`, without our helper; null: no such folder, or unreadable. */
	apworlds: z.number().nullable(),
	/** Its folder for the players' YAMLs. */
	players: z.string(),
	/** How many YAMLs are in `players`; null as for `apworlds`. */
	yamls: z.number().nullable(),
});
export type LogicSetup = z.infer<typeof LogicSetup>;

export const LogicSetupError = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("NotArchipelago") }),
	z.object({ kind: z.literal("NotExecutable") }),
	/** The Archipelago to set up is no longer the one shown. */
	z.object({ kind: z.literal("Changed") }),
	z.object({ kind: z.literal("WriteFailed"), detail: z.string() }),
	z.object({ kind: z.literal("SaveFailed"), detail: z.string() }),
]);
export type LogicSetupError = z.infer<typeof LogicSetupError>;

/** Why a chosen YAML isn't used (helper.rs `YamlError`). The slot keeps its YAML and its logic. */
export const YamlError = z.discriminatedUnion("kind", [
	/** A code, as in the detail of `bad_yaml`. */
	z.object({ kind: z.literal("Refused"), detail: z.string() }),
	/** The slot isn't one of yours in the running room, or no longer. */
	z.object({ kind: z.literal("NotRunning") }),
]);
export type YamlError = z.infer<typeof YamlError>;

export const ConnState = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("Connecting") }),
	z.object({ kind: z.literal("Connected") }),
	z.object({
		kind: z.literal("Reconnecting"),
		detail: z.object({ attempt: z.int(), retry_at: z.int() }),
	}),
	z.object({ kind: z.literal("Refused"), detail: z.array(z.string()) }),
	/** The room closed: nothing connects again by itself. */
	z.object({ kind: z.literal("Closed") }),
	z.object({
		kind: z.literal("WebTracker"),
		detail: z.object({ updated_at: z.int() }),
	}),
]);
export type ConnState = z.infer<typeof ConnState>;

/** Why a slot has no logic (helper.rs `Why`, which says more about each). */
export const LogicWhy = z.enum([
	"no_archipelago",
	"not_set_up",
	"no_tracker",
	"no_start",
	"timeout",
	"stopped",
	"no_apworld",
	"needs_yaml",
	"bad_yaml",
	"disabled",
	"generator",
	"crash",
]);
export type LogicWhy = z.infer<typeof LogicWhy>;

/** Your slot's logic (room.rs `SlotLogic`). */
export const SlotLogic = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("Loading") }),
	z.object({
		kind: z.literal("Ready"),
		/** How many missing locations are in logic, and whether the goal is. */
		detail: z.object({ in_logic: z.int(), goal: z.boolean() }),
	}),
	z.object({
		kind: z.literal("Unavailable"),
		/** `detail`: a code for the YAML reasons, else text from outside, not translated. */
		detail: z.object({ why: LogicWhy, detail: z.string().nullable() }),
	}),
]);
export type SlotLogic = z.infer<typeof SlotLogic>;

/** An item one of your slots received, and how many (ap/slot.rs `ItemCount`). The rest is about the
 * last of them. */
export const ReceivedItem = z.object({
	name: z.string(),
	count: z.int(),
	/** Its place among all the received items. */
	index: z.int(),
	/** The slot that found it; null for one the server itself gave, like the start inventory. */
	sender: z.string().nullable(),
	/** Those of all of them together. */
	flags: z.int(),
	/** Unix ms of its arrival; null if Amethyst wasn't connected then. */
	time: z.int().nullable(),
});
export type ReceivedItem = z.infer<typeof ReceivedItem>;

export const SlotRow = z.object({
	name: z.string(),
	game: z.string(),
	mine: z.boolean(),
	state: ConnState,
	checked: z.int(),
	total: z.int(),
	goal_status: z.int().nullable(),
	/** Unix ms of the slot's last item send (self-finds included), null until seen. */
	last_sent: z.int().nullable(),
	/** The newest item your slot received; null before any, and for the others' slots. */
	last_item: ReceivedItem.nullable(),
	/** Your slots' logic; null for the others', and for a SlotLock slot, which has none. */
	logic: SlotLogic.nullable(),
	/** Null unless `by`, your SlotLock slot, locks it: not to be played before it is open. */
	lock: z.object({ by: z.string(), open: z.boolean() }).nullable(),
	/** Your slots' hint points and what one hint costs; null for the others'. */
	hint_points: z.int().nullable(),
	hint_cost: z.int().nullable(),
	/** Ready logic with 0 checks in it, goal not done, locations left (room.rs `is_stuck`). */
	stuck: z.boolean(),
	/** Changes with what `get_slot` gives for it. */
	revision: z.int(),
});
export type SlotRow = z.infer<typeof SlotRow>;

/** A hint about one of your slots (ap/slot.rs `HintRow`): the item is named from the receiver's
 * game, the location from the finder's. `status` is a HintStatus: 0 unspecified, 10 no priority,
 * 20 avoid, 30 priority, 40 found. An empty `entrance` is none. */
export const HintRow = z.object({
	receiving: z.string(),
	finding: z.string(),
	item: z.string(),
	location: z.string(),
	entrance: z.string(),
	found: z.boolean(),
	status: z.int(),
	item_flags: z.int(),
});
export type HintRow = z.infer<typeof HintRow>;

export const Overview = z.object({
	room_id: z.string(),
	/** The saved name. */
	room_name: z.string(),
	/** The runner's id, new on every (re)start, 0 with none. Chat ids restart per runner. */
	runner: z.int(),
	seed_name: z.string(),
	banner: z
		.enum(["PasswordRejected", "PasswordUnavailable", "WebTrackerUnavailable"])
		.nullable(),
	/** Room news beside the banner, set until the room restarts. */
	notice: z
		.object({
			kind: z.literal("PortChanged"),
			detail: z.object({ server: z.string() }),
		})
		.nullable(),
	/** The room closed, and stays so until `reopenRoom`. */
	closed: z.boolean(),
	/** The slot whose connection carries the room's chat; null with none of yours. */
	chat_slot: z.string().nullable(),
	slots: z.array(SlotRow),
	/** Every hint about your slots, once each: unfound first, then by receiver, then by item. */
	hints: z.array(HintRow),
});
export type Overview = z.infer<typeof Overview>;

/** One of your slots, for its page (room.rs `SlotDetail`). */
export const SlotDetail = z.object({
	name: z.string(),
	game: z.string(),
	logic: SlotLogic,
	/** See `SlotRow`; 30 is a reached goal. */
	goal_status: z.int().nullable(),
	/** The logic takes the game's options from the slot's YAML, not from the room. */
	options_from_yaml: z.boolean(),
	/** The slot has a YAML of its own for its logic. */
	uses_yaml: z.boolean(),
	/** None of its changes gives a notification. */
	muted: z.boolean(),
	/** Received items by name, sorted by name. */
	items: z.array(ReceivedItem),
	/** Missing locations sorted by name. */
	missing: z.array(
		z.object({
			id: z.int(),
			name: z.string(),
			/** In the game's world; null when unknown. */
			region: z.string().nullable(),
			/** Null unless `logic` is Ready. */
			in_logic: z.boolean().nullable(),
		}),
	),
	/** Checked locations sorted by name; none of them is in `missing`. */
	done: z.array(
		z.object({
			id: z.int(),
			name: z.string(),
			/** See `missing`. */
			region: z.string().nullable(),
		}),
	),
});
export type SlotDetail = z.infer<typeof SlotDetail>;

// ap/print.rs: `flags` and `mine` are omitted when unset.
export const ChatPart = z.object({
	kind: z.enum([
		"text",
		"player",
		"item",
		"location",
		"entrance",
		"hint_status",
	]),
	text: z.string(),
	/** Item flags on items, the HintStatus value on hint statuses. */
	flags: z.int().optional(),
	/** A player part naming one of the user's slots. */
	mine: z.boolean().optional(),
});
export type ChatPart = z.infer<typeof ChatPart>;

export const ChatLine = z.object({
	/** The PrintJSON `type` (ItemSend, Chat, …); empty when absent. */
	kind: z.string(),
	parts: z.array(ChatPart),
	/** [sender, receiver] slots of an ItemSend. */
	item_send: z.tuple([z.int(), z.int()]).optional(),
});
export type ChatLine = z.infer<typeof ChatLine>;

/** `id` is monotonic per runner (restarts with `Overview.runner`); `time` is unix ms. */
export const ChatEntry = z.object({
	id: z.int(),
	time: z.int(),
	line: ChatLine,
	/** Names of your slots it is about (ap/print.rs `concerned`), sorted; none for a player's message. */
	slots: z.array(z.string()),
});
export type ChatEntry = z.infer<typeof ChatEntry>;

/** The `chat` event: new or changed lines of runner `runner` (see `Overview.runner`). */
export const ChatEvent = z.object({
	runner: z.int(),
	lines: z.array(ChatEntry),
});
export type ChatEvent = z.infer<typeof ChatEvent>;

export const SayError = z.enum(["NotConnected", "Invalid"]);
export type SayError = z.infer<typeof SayError>;

/** `Item` sends `!hint <target>`, `Location` sends `!hint_location <target>`. */
export type HintKind = "Item" | "Location";

/** Why request_hint sent nothing (room.rs `HintError`). */
export const HintError = z.enum([
	"UnknownSlot",
	"NotConnected",
	"UnknownName",
	"NotEnoughPoints",
]);
export type HintError = z.infer<typeof HintError>;

/** Your slot's game's own names, sorted (room.rs `HintNames`). */
export const HintNames = z.object({
	items: z.array(z.string()),
	locations: z.array(z.string()),
});
export type HintNames = z.infer<typeof HintNames>;

export const WebTracker = z.object({
	base: z.string(),
	room_id: z.string().nullable(),
	tracker_id: z.string(),
});
export type WebTracker = z.infer<typeof WebTracker>;

export const RoomPage = z.object({
	web_tracker: WebTracker,
	server: z.string().nullable(),
});
export type RoomPage = z.infer<typeof RoomPage>;

export const WebTrackerError = z.enum([
	"InvalidUrl",
	"NotFound",
	"Unreachable",
]);
export type WebTrackerError = z.infer<typeof WebTrackerError>;

/** settings.rs `NotifyTypes`: which types of notification are on, for every slot. */
export const NotifyTypes = z.object({
	/** New checks in logic. */
	unlocked: z.boolean(),
	/** A slot no longer stuck. */
	unstuck: z.boolean(),
	hint: z.boolean(),
	/** A slot's goal comes into logic. */
	goal_achievable: z.boolean(),
	/** Any player's goal. */
	goal_reached: z.boolean(),
});
export type NotifyTypes = z.infer<typeof NotifyTypes>;

/** A notification (app.rs `RoomNote`), in the language of when it came. */
export const RoomNote = z.object({
	/** Null when it belongs to no room. */
	room: z.string().nullable(),
	/** Unique across rooms and launches, and growing. */
	id: z.int(),
	/** Unix ms. */
	time: z.int(),
	/** `keyring`: a password left in the keyring; `title` is the room it was for. */
	kind: z.enum(["checks", "hint", "goal", "keyring"]),
	/** Your slot it is about; null for a goal reached and without a room. `title` can say more than it. */
	slot: z.string().nullable(),
	/** Plain text, like `body`: both hold names that other players chose. */
	title: z.string(),
	/** Lines split by `\n`; can be empty. */
	body: z.string(),
	read: z.boolean(),
});
export type RoomNote = z.infer<typeof RoomNote>;

// Strict: the UI must never receive a password.
export const RoomEdit = z.strictObject({
	id: z.string(),
	name: z.string(),
	server: z.string(),
	has_password: z.boolean(),
	known_slot: z.string(),
	seed_name: z.string(),
	team: z.int(),
	my_slots: z.array(z.string()),
	slots: z.array(ProbeSlot),
	web_tracker: WebTracker.nullable(),
});
export type RoomEdit = z.infer<typeof RoomEdit>;

/** The password goes in here only; it never comes back. Empty or absent means no password. */
export type SaveRoomInput = {
	name: string;
	server: string;
	password?: string;
	known_slot: string;
	seed_name: string;
	my_slots: string[];
	slots: ProbeSlot[];
	/** Hosted rooms only; absent means none. */
	web_tracker?: WebTracker | null;
	/** Absent means 0. */
	team?: number;
};

/** Keep: keyring untouched. Set: a new non-empty password. Clear: the room has no password. */
export type PasswordChange =
	| { kind: "Keep" }
	| { kind: "Set"; detail: string }
	| { kind: "Clear" };

export type UpdateRoomInput = Omit<SaveRoomInput, "password"> & {
	password: PasswordChange;
};

export type Result<T, E> = { ok: true; value: T } | { ok: false; error: E };

// A Rust `Err` rejects the invoke promise with the serialised error.
async function call<T, E>(
	cmd: string,
	args: Record<string, unknown>,
	ok: z.ZodType<T>,
	err: z.ZodType<E>,
): Promise<Result<T, E>> {
	try {
		return { ok: true, value: ok.parse(await invoke(cmd, args)) };
	} catch (e) {
		const error = err.safeParse(e);
		if (error.success) return { ok: false, error: error.data };
		throw e;
	}
}

export async function listRooms(): Promise<RoomsState> {
	return RoomsState.parse(await invoke("list_rooms"));
}

/** A password that stays in the keyring comes as a notification, here and in `updateRoom`. */
export async function deleteRoom(id: string): Promise<void> {
	await invoke("delete_room", { id });
}

/** With an empty password and `room_id`, Rust probes with that room's saved password. */
export function probeRoom(args: {
	server: string;
	password: string;
	slot: string;
	room_id?: string;
}): Promise<Result<RoomProbe, ProbeError>> {
	return call("probe_room", args, RoomProbe, ProbeError);
}

/** Resolves with the new room's id. */
export function saveRoom(
	input: SaveRoomInput,
): Promise<Result<string, SaveError>> {
	return call("save_room", { input }, z.string(), SaveError);
}

/** A saved room for the edit screen; it never carries the password. */
export async function getRoom(id: string): Promise<RoomEdit> {
	return RoomEdit.parse(await invoke("get_room", { id }));
}

/** Restarts the room if it is the active one; an inactive room stays inactive. */
export function updateRoom(
	id: string,
	input: UpdateRoomInput,
): Promise<Result<null, SaveError>> {
	return call("update_room", { id, input }, z.null(), SaveError);
}

export async function activateRoom(id: string): Promise<void> {
	await invoke("activate_room", { id });
}

/** `activateRoom` for a room that closed: has its host start it again first, which can take 30 s. */
export async function reopenRoom(id: string): Promise<void> {
	await invoke("reopen_room", { id });
}

export async function disconnectRoom(): Promise<void> {
	await invoke("disconnect_room");
}

/** Null when no room is active. */
export async function getOverview(): Promise<Overview | null> {
	return Overview.nullable().parse(await invoke("get_overview"));
}

/** One of your slots in the active room; null for others' slots or with no active room. */
export async function getSlot(name: string): Promise<SlotDetail | null> {
	return SlotDetail.nullable().parse(await invoke("get_slot", { name }));
}

/** Silences your slot's notifications, or not; no restart. Rejects with a message and
 * changes nothing for others' slots, no active room or a failed save. */
export async function setSlotMuted(
	name: string,
	muted: boolean,
): Promise<void> {
	await invoke("set_slot_muted", { name, muted });
}

export function onOverview(cb: (o: Overview) => void): Promise<UnlistenFn> {
	return listen("overview", (e) => cb(Overview.parse(e.payload)));
}

/** The active room's chat buffer, oldest first; empty with no active room. */
export async function getChat(): Promise<ChatEntry[]> {
	return z.array(ChatEntry).parse(await invoke("get_chat"));
}

/** Sends `text` as your slot `slot`; only that slot gets the answer to a `!command`. */
export function sendChat(
	slot: string,
	text: string,
): Promise<Result<null, SayError>> {
	return call("send_chat", { slot, text }, z.null(), SayError);
}

/** Hint autocomplete for your slot; null for others' slots or with no active room. */
export async function getHintNames(name: string): Promise<HintNames | null> {
	return HintNames.nullable().parse(await invoke("get_hint_names", { name }));
}

/** Sends the hint on your slot `name`'s own connection (not the chat slot's). It shows up in
 * `Overview.hints` when the server answers; no active room is `NotConnected`. */
export function requestHint(
	name: string,
	kind: HintKind,
	target: string,
): Promise<Result<null, HintError>> {
	return call("request_hint", { name, kind, target }, z.null(), HintError);
}

export function resolveRoomPage(
	url: string,
): Promise<Result<RoomPage, WebTrackerError>> {
	return call("resolve_room_page", { url }, RoomPage, WebTrackerError);
}

/** Null: no Archipelago was found. */
export async function getLogicSetup(): Promise<LogicSetup | null> {
	return LogicSetup.nullable().parse(await invoke("get_logic_setup"));
}

/** Opens a file dialog; a cancelled one gives the current setup. */
export function chooseArchipelago(): Promise<
	Result<LogicSetup | null, LogicSetupError>
> {
	return call("choose_archipelago", {}, LogicSetup.nullable(), LogicSetupError);
}

/** Installs the helper file in `worlds`. `path`: the Archipelago shown to the user. */
export function setUpHelper(
	path: string,
): Promise<Result<LogicSetup | null, LogicSetupError>> {
	return call(
		"set_up_helper",
		{ path },
		LogicSetup.nullable(),
		LogicSetupError,
	);
}

/** Loads all your slots' logic again, on what is set up now, without a reconnection. Those with none
 * show `Loading`, then what comes of it, in the next `overview` events. `setUpHelper` and
 * `chooseArchipelago` do it too. */
export async function retryLogic(): Promise<void> {
	await invoke("retry_logic");
}

/** Asks for your slot's YAML with a file dialog, which only Rust sees; false if it is cancelled. Resolves
 * once the helper has taken the file: the logic it gives comes in the next `overview` events. */
export function chooseSlotYaml(
	name: string,
): Promise<Result<boolean, YamlError>> {
	return call("choose_slot_yaml", { name }, z.boolean(), YamlError);
}

/** The language of Rust's notifications. Unlike Paraglide's `setLocale`, the page doesn't change. */
export async function setLocale(locale: "en" | "fr"): Promise<void> {
	await invoke("set_locale", { locale });
}

export async function getNotifyTypes(): Promise<NotifyTypes> {
	return NotifyTypes.parse(await invoke("get_notify_types"));
}

/** The last `setNotifyTypes` call, settled once it is over. */
let typesSaved: Promise<unknown> = Promise.resolve();

/** Saves which types are on: all of them, not only what changed. Calls are sent one at a time, so
 * the last one wins. Rejects with a message and changes nothing when the save fails. */
export function setNotifyTypes(types: NotifyTypes): Promise<void> {
	const save = typesSaved.then(() =>
		invoke<void>("set_notify_types", { types }),
	);
	typesSaved = save.catch(() => {});
	return save;
}

/** Whether the system shows the notifications too. */
export async function getSystemNotes(): Promise<boolean> {
	return z.boolean().parse(await invoke("get_system_notes"));
}

/** Rejects with a message and changes nothing when that can't be saved. */
export async function setSystemNotes(on: boolean): Promise<void> {
	await invoke("set_system_notes", { on });
}

/**
 * New chat lines, and those now about one more of your slots, batched (≤ 4/s). An id already shown
 * replaces its line. Ids restart with each runner: reload with `getChat` when `Overview.runner`
 * changes, and ignore events of another runner.
 */
export function onChat(cb: (e: ChatEvent) => void): Promise<UnlistenFn> {
	return listen("chat", (e) => cb(ChatEvent.parse(e.payload)));
}

/** The active room's notifications and those without a room, newest first. */
export async function getNotes(): Promise<RoomNote[]> {
	return z.array(RoomNote).parse(await invoke("get_notes"));
}

/** Marks these as read, whichever room they are of. Rejects with a message when that can't be saved. */
export async function readNotes(ids: number[]): Promise<void> {
	await invoke("read_notes", { ids });
}

/** New notifications, once saved; it can be of a room that was just left. */
export function onNote(cb: (n: RoomNote) => void): Promise<UnlistenFn> {
	return listen("note", (e) => cb(RoomNote.parse(e.payload)));
}
