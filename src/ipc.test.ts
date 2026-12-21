import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import {
	activateRoom,
	deleteRoom,
	disconnectRoom,
	getOverview,
	listRooms,
	Overview,
	onOverview,
	ProbeError,
	probeRoom,
	RoomProbe,
	RoomSummary,
	RoomsState,
	SaveError,
	SlotRow,
	saveRoom,
} from "./ipc.ts";
import { createMock, seedMock } from "./mock/ipc.ts";

// mockIPC writes to `window`; Vitest runs in Node, so alias it to globalThis.
beforeAll(() => {
	vi.stubGlobal("window", globalThis);
});
afterEach(() => clearMocks());

const row = {
	name: "P1",
	game: "G",
	mine: true,
	state: { kind: "Refused", detail: ["InvalidSlot"] },
	checked: 1,
	total: 2,
	goal_status: 30,
	last_activity: null,
	items_received: 3,
	last_item: { name: "Surf", sender: "Bob" },
};

test("schemas accept the Rust serde shapes", () => {
	// Same JSON as room.rs `ipc_shapes_are_snake_case_with_tagged_enums`.
	expect(
		Overview.parse({
			room_id: "r",
			seed_name: "s",
			banner: "PasswordUnavailable",
			slots: [row],
		}).slots[0],
	).toEqual(row);
	expect(
		SlotRow.shape.state.parse({
			kind: "Reconnecting",
			detail: { attempt: 1, retry_at: 5 },
		}),
	).toBeTruthy();
	expect(
		SlotRow.shape.state.parse({
			kind: "WebTracker",
			detail: { updated_at: 9 },
		}),
	).toBeTruthy();
	expect(Overview.shape.banner.parse("WebTrackerUnavailable")).toBe(
		"WebTrackerUnavailable",
	);
	expect(ProbeError.parse({ kind: "Other", detail: "x" })).toBeTruthy();
});

test("schemas accept the mock fixtures", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=2&mockActive=1"));
	RoomsState.parse(await mock.handle("list_rooms", {}));
	const probe = RoomProbe.parse(
		await mock.handle("probe_room", {
			server: "localhost:38281",
			password: "",
			slot: "Gravi_Emerald",
		}),
	);
	expect(probe.slots).toHaveLength(12);
	for (let i = 0; i < 3; i++) {
		Overview.parse(mock.tick());
	}
	ProbeError.parse(
		await mock
			.handle("probe_room", { server: "h:1", password: "wrong", slot: "x" })
			.catch((e) => e),
	);
	SaveError.parse(
		await mock
			.handle("save_room", {
				input: {
					name: "n",
					server: "h:1",
					password: "nokeyring",
					known_slot: "x",
					seed_name: "s",
					my_slots: ["x"],
					slots: [],
				},
			})
			.catch((e) => e),
	);
});

test("SlotRow rejects a row missing state", () => {
	const { state: _, ...noState } = row;
	expect(SlotRow.safeParse(noState).success).toBe(false);
});

test("RoomSummary rejects a password key", () => {
	const room = {
		id: "r",
		name: "n",
		server: "h:1",
		has_password: true,
		seed_name: "s",
		my_slots: [],
	};
	expect(RoomSummary.safeParse(room).success).toBe(true);
	expect(RoomSummary.safeParse({ ...room, password: "pw" }).success).toBe(
		false,
	);
});

test("wrappers call the documented commands", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC(
		(cmd, args) => {
			calls.push([cmd, args]);
			return mock.handle(cmd, args);
		},
		{ shouldMockEvents: true },
	);

	await listRooms();
	await getOverview();
	await activateRoom("room-1");
	await disconnectRoom();
	const probe = await probeRoom({
		server: "h:1",
		password: "",
		slot: "Gravi_Emerald",
	});
	expect(probe.ok).toBe(true);
	const saved = await saveRoom({
		name: "n",
		server: "h:1",
		known_slot: "Gravi_Emerald",
		seed_name: "s",
		my_slots: ["Gravi_Emerald"],
		slots: [],
	});
	expect(saved.ok).toBe(true);
	await deleteRoom("room-1");

	expect(calls.map(([cmd]) => cmd)).toEqual([
		"list_rooms",
		"get_overview",
		"activate_room",
		"disconnect_room",
		"probe_room",
		"save_room",
		"delete_room",
	]);
	expect(calls[2][1]).toEqual({ id: "room-1" });
	expect(calls[4][1]).toEqual({
		server: "h:1",
		password: "",
		slot: "Gravi_Emerald",
	});
	expect(calls[5][1]).toMatchObject({ input: { known_slot: "Gravi_Emerald" } });
	expect(calls[6][1]).toEqual({ id: "room-1" });
});

test("probe and save errors come back as typed results", async () => {
	const mock = createMock(new URLSearchParams());
	mockIPC((cmd, args) => mock.handle(cmd, args));
	expect(
		await probeRoom({ server: "h:1", password: "wrong", slot: "x" }),
	).toEqual({ ok: false, error: { kind: "WrongPassword" } });
	expect(
		await probeRoom({ server: "h:1", password: "", slot: "nobody" }),
	).toEqual({ ok: false, error: { kind: "UnknownSlot" } });
	expect(
		await saveRoom({
			name: "n",
			server: "h:1",
			password: "nokeyring",
			known_slot: "x",
			seed_name: "s",
			my_slots: ["x"],
			slots: [],
		}),
	).toEqual({ ok: false, error: { kind: "SecretStoreUnavailable" } });
});

test("onOverview delivers parsed overview events", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });
	const got: Overview[] = [];
	const unlisten = await onOverview((o) => got.push(o));
	await mock.emitTick();
	unlisten();
	expect(got).toHaveLength(1);
	expect(got[0].slots).toHaveLength(12);
});

test("mock delete records the call and can report an unavailable keyring", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=2&mockNoKeyring=1"));
	expect(await mock.handle("delete_room", { id: "room-1" })).toEqual({
		keyring_unavailable: true,
	});
	// room-2 has no password, so there is no keyring entry to lose.
	expect(await mock.handle("delete_room", { id: "room-2" })).toEqual({
		keyring_unavailable: false,
	});
	expect(mock.calls.map((c) => c.cmd)).toEqual(["delete_room", "delete_room"]);
	expect(RoomsState.parse(await mock.handle("list_rooms", {})).rooms).toEqual(
		[],
	);
});

test("mock banner param and state round trip", async () => {
	const mock = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockBanner=PasswordRejected"),
	);
	const o = Overview.parse(await mock.handle("get_overview", {}));
	expect(o.banner).toBe("PasswordRejected");
	expect(o.slots).toHaveLength(12);
	expect(
		seedMock(new URLSearchParams("mockRooms=1&mockBanner=nope")).banner,
	).toBeNull();

	const state = seedMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	await createMock(new URLSearchParams(), state).handle("disconnect_room", {});
	const restored = createMock(
		new URLSearchParams(),
		JSON.parse(JSON.stringify(state)),
	);
	expect(await restored.handle("get_overview", {})).toBeNull();
	expect(await restored.handle("list_rooms", {})).toMatchObject({
		active: null,
	});
});
