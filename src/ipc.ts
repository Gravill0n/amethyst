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
	z.object({ kind: z.literal("Other"), detail: z.string() }),
]);
export type SaveError = z.infer<typeof SaveError>;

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

export const SlotRow = z.object({
	name: z.string(),
	game: z.string(),
	mine: z.boolean(),
	state: ConnState,
	checked: z.int(),
	total: z.int(),
	goal_status: z.int().nullable(),
	last_activity: z.int().nullable(),
	items_received: z.int().nullable(),
	last_item: z.object({ name: z.string(), sender: z.string() }).nullable(),
	/** Unix ms of the slot's last item send (self-finds included), null until seen. */
	last_sent: z.int().nullable(),
});
export type SlotRow = z.infer<typeof SlotRow>;

export const Overview = z.object({
	room_id: z.string(),
	seed_name: z.string(),
	banner: z
		.enum(["PasswordRejected", "PasswordUnavailable", "WebTrackerUnavailable"])
		.nullable(),
	/** The slot whose connection carries the room's chat; null with none of yours. */
	chat_slot: z.string().nullable(),
	slots: z.array(SlotRow),
});
export type Overview = z.infer<typeof Overview>;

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

/** `id` is monotonic per runner (restarts when a room is activated); `time` is unix ms. */
export const ChatEntry = z.object({
	id: z.int(),
	time: z.int(),
	line: ChatLine,
});
export type ChatEntry = z.infer<typeof ChatEntry>;

export const SayError = z.enum(["NotConnected", "Invalid"]);
export type SayError = z.infer<typeof SayError>;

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

export const DeleteResult = z.object({ keyring_unavailable: z.boolean() });
export type DeleteResult = z.infer<typeof DeleteResult>;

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

export function probeRoom(args: {
	server: string;
	password: string;
	slot: string;
}): Promise<Result<RoomProbe, ProbeError>> {
	return call("probe_room", args, RoomProbe, ProbeError);
}

/** Resolves with the new room's id. */
export function saveRoom(
	input: SaveRoomInput,
): Promise<Result<string, SaveError>> {
	return call("save_room", { input }, z.string(), SaveError);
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

export function resolveRoomPage(
	url: string,
): Promise<Result<RoomPage, WebTrackerError>> {
	return call("resolve_room_page", { url }, RoomPage, WebTrackerError);
}

/**
 * New chat lines, batched (≤ 4/s). Ids restart when another room is activated: reload with
 * `getChat` then, and drop entries whose id is already shown.
 */
export function onChat(cb: (lines: ChatEntry[]) => void): Promise<UnlistenFn> {
	return listen("chat", (e) => cb(z.array(ChatEntry).parse(e.payload)));
}
