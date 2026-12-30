// IPC contract with the Rust side (src-tauri/src/{rooms,room}.rs, ap/slot.rs).
// Fields are snake_case and enums are serde-tagged `{kind, detail}`, exactly as Rust serialises them.
// Commands: https://v2.tauri.app/develop/calling-rust/  Events: https://v2.tauri.app/develop/calling-frontend/
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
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

export const ConnState = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("Connecting") }),
	z.object({ kind: z.literal("Connected") }),
	z.object({
		kind: z.literal("Reconnecting"),
		detail: z.object({ attempt: z.int(), retry_at: z.int() }),
	}),
	z.object({ kind: z.literal("Refused"), detail: z.array(z.string()) }),
	z.object({
		kind: z.literal("WebTracker"),
		detail: z.object({ updated_at: z.int() }),
	}),
]);
export type ConnState = z.infer<typeof ConnState>;

/** Your slot's pack engine (room.rs `SlotLogic`). `in_logic`: missing locations at `Normal`;
 * `errors`: how many errors the pack logged (a pack that maps nothing is `NoPack`). */
export const SlotLogic = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("Loading") }),
	z.object({
		kind: z.literal("Ready"),
		detail: z.object({
			in_logic: z.int(),
			pack: z.string(),
			errors: z.int(),
		}),
	}),
	z.object({
		kind: z.literal("NoPack"),
		detail: z.object({ errors: z.int() }),
	}),
	z.object({ kind: z.literal("Failed"), detail: z.string() }),
]);
export type SlotLogic = z.infer<typeof SlotLogic>;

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
	/** Your slots' logic; null for the others'. */
	logic: SlotLogic.nullable(),
	/** Your slots' hint points and what one hint costs; null for the others'. */
	hint_points: z.int().nullable(),
	hint_cost: z.int().nullable(),
	/** Ready pack with 0 checks in logic, goal not done, locations left (room.rs `is_stuck`). */
	stuck: z.boolean(),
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
	/** The slot whose connection carries the room's chat; null with none of yours. */
	chat_slot: z.string().nullable(),
	slots: z.array(SlotRow),
	/** Every hint about your slots, once each: unfound first, then by receiver, then by item. */
	hints: z.array(HintRow),
});
export type Overview = z.infer<typeof Overview>;

/** A slot's saved pack choice (room.rs `SlotChoice`); also `set_slot_pack`'s argument. */
export const PackChoice = z.discriminatedUnion("kind", [
	z.object({ kind: z.literal("Auto") }),
	z.object({ kind: z.literal("None") }),
	z.object({
		kind: z.literal("Pack"),
		detail: z.object({ uid: z.string(), variant: z.string() }),
	}),
]);
export type PackChoice = z.infer<typeof PackChoice>;

/** pack/rules.rs `AccessibilityLevel`. */
export const AccessibilityLevel = z.enum([
	"None",
	"Partial",
	"Inspect",
	"SequenceBreak",
	"Normal",
	"Cleared",
]);
export type AccessibilityLevel = z.infer<typeof AccessibilityLevel>;

/** One of your slots, for its page (room.rs `SlotDetail`). */
export const SlotDetail = z.object({
	name: z.string(),
	game: z.string(),
	logic: SlotLogic,
	/** The pack the slot runs; null with none. */
	pack: z
		.object({
			uid: z.string(),
			name: z.string(),
			version: z.string(),
			variant: z.string(),
		})
		.nullable(),
	choice: PackChoice,
	/** None of its changes gives a notification. */
	muted: z.boolean(),
	/** The location that is its goal: your pick, else the known one; null with neither. `location` is
	 * "Unknown" for a pick until the slot connects; `level` is what the pack's rules give it, checked or
	 * not (never "Cleared"), and null without a pack level for it. */
	goal: z
		.object({
			location: z.string(),
			picked: z.boolean(),
			level: AccessibilityLevel.nullable(),
		})
		.nullable(),
	/** The folders searched for packs. */
	pack_dirs: z.array(z.string()),
	/** The pack's first errors (at most 20). */
	errors: z.array(z.string()),
	/** Received items grouped by name, sorted by name. */
	items: z.array(z.object({ name: z.string(), count: z.int() })),
	/** Missing locations sorted by name; `level` is null without a pack level for it. */
	missing: z.array(
		z.object({
			id: z.int(),
			name: z.string(),
			level: AccessibilityLevel.nullable(),
		}),
	),
});
export type SlotDetail = z.infer<typeof SlotDetail>;

/** An installed pack (pack/catalog.rs `PackInfo`); `variants` are its `ap` ones, in manifest order. */
export const PackInfo = z.object({
	uid: z.string(),
	name: z.string(),
	game_name: z.string(),
	version: z.string(),
	variants: z.array(z.object({ uid: z.string(), display_name: z.string() })),
});
export type PackInfo = z.infer<typeof PackInfo>;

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
});
export type ChatEntry = z.infer<typeof ChatEntry>;

/** The `chat` event: new lines of runner `runner` (see `Overview.runner`). */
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

/** packui.rs `PackUi`: a slot pack's static UI, rebuilt only when its `rev` changes. */
const Shape = z.enum(["rect", "diamond", "trapezoid"]).nullable();
export const PackUi = z.object({
	rev: z.int(),
	/** The first of `tracker_default`, `tracker_horizontal`, `tracker_vertical` the pack has. */
	root: z.string().nullable(),
	/** `settings_popup` when the pack has it. */
	settings: z.string().nullable(),
	/** Raw PopTracker layouts reachable from `root` and `settings`, by key. */
	layouts: z.record(z.string(), z.unknown()),
	smooth: z.object({ items: z.boolean(), maps: z.boolean() }),
	/** `settings.json` `disabled_image_filter` (default `grey`): what `@disabled` stands for. */
	disabled_filter: z.string(),
	maps: z.record(
		z.string(),
		z.object({
			img: z.string(),
			location_size: z.int(),
			location_border_thickness: z.int(),
			location_shape: Shape,
		}),
	),
	/** Per map, its pins with the map's defaults applied. */
	pins: z.record(
		z.string(),
		z.array(
			z.object({
				location: z.string(),
				x: z.int(),
				y: z.int(),
				size: z.int(),
				border: z.int(),
				shape: Shape,
			}),
		),
	),
	/** By location ID; `sections` index is what `clickSection` takes. */
	locations: z.record(
		z.string(),
		z.object({
			name: z.string(),
			sections: z.array(
				z.object({
					name: z.string(),
					count: z.int(),
					hosted: z.array(z.string()),
					img: z.string().nullable(),
					opened_img: z.string().nullable(),
					overlay_bg: z.string().nullable(),
					/** Index into `PackState.sections` (a `ref` points at its target). */
					real: z.int(),
				}),
			),
		}),
	),
});
export type PackUi = z.infer<typeof PackUi>;

/** An item as PopTracker shows it; `icon` is `path` or `path:mods`, an empty `overlay` is none. */
export const ItemUi = z.object({
	name: z.string(),
	icon: z.string(),
	overlay: z.string(),
	overlay_color: z.string(),
	overlay_bg: z.string(),
	overlay_align: z.enum(["left", "center", "right"]),
	/** 0 or less: that much off the default size. */
	overlay_font_size: z.int(),
	overridden: z.boolean(),
});
export type ItemUi = z.infer<typeof ItemUi>;

/** `Tracker:UiHint`; apply those with a higher `seq` than the last applied, in order. */
export const Hint = z.object({
	seq: z.int(),
	name: z.string(),
	value: z.string(),
});
export type Hint = z.infer<typeof Hint>;

/** packui.rs `PackState`: a slot pack's dynamic state, per evaluation. */
export const PackState = z.object({
	rev: z.int(),
	/** The `PackUi.rev` it goes with: refetch the UI when it changes. */
	ui_rev: z.int(),
	/** By item code. */
	items: z.record(z.string(), ItemUi),
	/** Per section index: [available, level, visible, highlight, reach]; levels as rules.rs numbers
	 * them. `reach` is `Tracker::isReachable`'s rule level, which `level` replaces with Cleared. */
	sections: z.array(z.tuple([z.int(), z.int(), z.boolean(), z.int(), z.int()])),
	/** Per map, [state, highlight] aligned with `PackUi.pins`; state −1 is hidden. */
	pins: z.record(z.string(), z.array(z.tuple([z.int(), z.int()]))),
	overrides: z.int(),
	hints: z.array(Hint),
});
export type PackState = z.infer<typeof PackState>;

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

export type ItemButton = "Left" | "Right" | "Middle" | "Back" | "Forward";

export const DeleteResult = z.object({ keyring_unavailable: z.boolean() });
export type DeleteResult = z.infer<typeof DeleteResult>;

/** update_room's result: `keyring_unavailable` after a Clear whose keyring entry stayed behind. */
export const UpdateResult = DeleteResult;
export type UpdateResult = DeleteResult;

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

export async function deleteRoom(id: string): Promise<DeleteResult> {
	return DeleteResult.parse(await invoke("delete_room", { id }));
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
): Promise<Result<UpdateResult, SaveError>> {
	return call("update_room", { id, input }, UpdateResult, SaveError);
}

export async function activateRoom(id: string): Promise<void> {
	await invoke("activate_room", { id });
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

export async function listPacks(): Promise<PackInfo[]> {
	return z.array(PackInfo).parse(await invoke("list_packs"));
}

/** Saves the slot's pack choice and restarts the room. */
export async function setSlotPack(
	name: string,
	choice: PackChoice,
): Promise<void> {
	await invoke("set_slot_pack", { name, choice });
}

/** Silences your slot's notifications, or not; no restart. Like `setSlotGoal`, rejects with a
 * message and changes nothing for others' slots, no active room or a failed save. */
export async function setSlotMuted(
	name: string,
	muted: boolean,
): Promise<void> {
	await invoke("set_slot_muted", { name, muted });
}

/** Picks your slot's goal: one of `getHintNames`' locations, exactly. Null goes back to the known
 * goal. Also rejects an unknown location, or any before the slot first connects. */
export async function setSlotGoal(
	name: string,
	location: string | null,
): Promise<void> {
	await invoke("set_slot_goal", { name, location });
}

export function onOverview(cb: (o: Overview) => void): Promise<UnlistenFn> {
	return listen("overview", (e) => cb(Overview.parse(e.payload)));
}

/** The active room's chat buffer, oldest first; empty with no active room. */
export async function getChat(): Promise<ChatEntry[]> {
	return z.array(ChatEntry).parse(await invoke("get_chat"));
}

export function sendChat(text: string): Promise<Result<null, SayError>> {
	return call("send_chat", { text }, z.null(), SayError);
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

/**
 * New chat lines, batched (≤ 4/s). Ids restart with each runner: reload with `getChat` when
 * `Overview.runner` changes, ignore events of another runner, and drop ids already shown.
 */
export function onChat(cb: (e: ChatEvent) => void): Promise<UnlistenFn> {
	return listen("chat", (e) => cb(ChatEvent.parse(e.payload)));
}

// Pack UI commands reject with "no active room", "not one of your slots" or "no pack".

/** Null until the slot's pack has evaluated once. */
export async function getPackUi(name: string): Promise<PackUi | null> {
	return PackUi.nullable().parse(await invoke("get_pack_ui", { name }));
}

/** Null before the first evaluation, or while its `rev` is still `since`. */
export async function getPackState(
	name: string,
	since: number | null,
): Promise<PackState | null> {
	return PackState.nullable().parse(
		await invoke("get_pack_state", { name, since }),
	);
}

/** A manual click on item `code`, pinned until `resetOverrides`. */
export async function clickItem(
	name: string,
	code: string,
	button: ItemButton,
): Promise<void> {
	await invoke("click_item", { name, code, button });
}

/** Left clears one chest of section `section` (its index in the location), Right un-clears one. */
export async function clickSection(
	name: string,
	location: string,
	section: number,
	button: "Left" | "Right",
): Promise<void> {
	await invoke("click_section", { name, location, section, button });
}

/** Drops the slot's manual overrides and replays its AP data. */
export async function resetOverrides(name: string): Promise<void> {
	await invoke("reset_overrides", { name });
}

/**
 * A pack image of `runner`'s (`Overview.runner`) slot `slot`, served by the `pack:` scheme
 * (`pack_file` in src-tauri/src/app.rs). `convertFileSrc` encodes the whole path once; the slot is
 * encoded once more since slot names may hold `/`.
 */
export function packImageUrl(
	runner: number,
	slot: string,
	path: string,
): string {
	return convertFileSrc(
		`${runner}/${encodeURIComponent(slot)}/${path}`,
		"pack",
	);
}
