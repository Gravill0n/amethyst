import { readFileSync } from "node:fs";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import {
	activateRoom,
	ChatEntry,
	ChatEvent,
	ChatPart,
	chooseArchipelago,
	chooseSlotYaml,
	deleteRoom,
	disconnectRoom,
	getChat,
	getHintNames,
	getLogicSetup,
	getNotes,
	getNotifyTypes,
	getOverview,
	getRoom,
	getSlot,
	getSystemNotes,
	HintError,
	HintNames,
	HintRow,
	LogicSetup,
	LogicSetupError,
	LogicWhy,
	listRooms,
	NotifyTypes,
	Overview,
	onChat,
	onNote,
	onOverview,
	ProbeError,
	probeRoom,
	RoomEdit,
	RoomNote,
	RoomPage,
	RoomProbe,
	RoomSummary,
	RoomsState,
	readNotes,
	requestHint,
	resolveRoomPage,
	SaveError,
	SayError,
	SlotDetail,
	SlotLogic,
	SlotRow,
	saveRoom,
	sendChat,
	setLocale,
	setNotifyTypes,
	setSlotMuted,
	setSystemNotes,
	setUpHelper,
	type UpdateRoomInput,
	updateRoom,
	WebTrackerError,
	type YamlError,
} from "./ipc.ts";
import { createMock, type MockState, seedMock } from "./mock/ipc.ts";

// mockIPC writes to `window`; Vitest runs in Node, so alias it to globalThis.
beforeAll(() => {
	vi.stubGlobal("window", globalThis);
	// For the mock's notifications.
	vi.stubGlobal("localStorage", { getItem: () => "en", setItem() {} });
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
	last_sent: 7,
	last_item: { name: "Potion", sender: "P2", flags: 1, time: 8 },
	logic: { kind: "Ready", detail: { in_logic: 4, goal: true } },
	hint_points: 12,
	hint_cost: 5,
	stuck: false,
};
const hint = {
	receiving: "P1",
	finding: "P2",
	item: "Hookshot",
	location: "P2's spot",
	entrance: "Misery Mire",
	found: false,
	status: 30,
	item_flags: 1,
};

test("schemas accept the Rust serde shapes", () => {
	// Same JSON as room.rs `ipc_shapes_are_snake_case_with_tagged_enums`.
	const o = Overview.parse({
		room_id: "r",
		room_name: "Weekly",
		runner: 3,
		seed_name: "s",
		banner: "PasswordUnavailable",
		notice: { kind: "PortChanged", detail: { server: "h:2" } },
		closed: true,
		chat_slot: "P1",
		slots: [row],
		hints: [hint],
	});
	expect(o.slots[0]).toEqual(row);
	expect(o.hints).toEqual([hint]);
	expect(o.room_name).toBe("Weekly");
	// Others' rows: no item, no points, no cost.
	const other = { last_item: null, hint_points: null, hint_cost: null };
	expect(SlotRow.parse({ ...row, ...other })).toMatchObject(other);
	// From the server itself, before this connection.
	const start = { name: "Potion", sender: null, flags: 0, time: null };
	expect(SlotRow.parse({ ...row, last_item: start }).last_item).toEqual(start);
	expect(HintRow.safeParse({ ...hint, found: undefined }).success).toBe(false);
	// Same JSON as room.rs `hint_requests_go_on_the_requesting_slots_own_connection`.
	expect(
		HintNames.parse({
			items: ["Badge", "Potion"],
			locations: ["Cave", "Route 103"],
		}).locations,
	).toEqual(["Cave", "Route 103"]);
	for (const e of [
		"UnknownSlot",
		"NotConnected",
		"UnknownName",
		"NotEnoughPoints",
	])
		expect(HintError.parse(e)).toBe(e);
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
	expect(SlotRow.shape.state.parse({ kind: "Closed" })).toBeTruthy();
	expect(Overview.shape.banner.parse("WebTrackerUnavailable")).toBe(
		"WebTrackerUnavailable",
	);
	expect(ProbeError.parse({ kind: "Other", detail: "x" })).toBeTruthy();
	// Same JSON as ap/print.rs and ap/slot.rs: `flags`, `mine`, `item_send` omitted when unset.
	expect(
		ChatEntry.parse({
			id: 0,
			time: 5,
			line: {
				kind: "ItemSend",
				parts: [
					{ kind: "player", text: "G", mine: true },
					{ kind: "item", text: "Surf", flags: 1 },
					{ kind: "text", text: " (" },
				],
				item_send: [1, 2],
			},
			slots: ["G"],
		}),
	).toMatchObject({ line: { item_send: [1, 2] }, slots: ["G"] });
	// Same JSON as app.rs `chat_event_carries_its_runner`.
	expect(ChatEvent.parse({ runner: 2, lines: [] }).runner).toBe(2);
	expect(SayError.parse("NotConnected")).toBe("NotConnected");
	expect(WebTrackerError.parse("InvalidUrl")).toBe("InvalidUrl");
	expect(
		RoomPage.parse({
			web_tracker: { base: "https://h", room_id: null, tracker_id: "t" },
			server: null,
		}),
	).toBeTruthy();
});

test("logic and slot detail schemas accept the Rust serde shapes", () => {
	// Same JSON as room.rs `ipc_shapes_are_snake_case_with_tagged_enums`.
	for (const logic of [
		{ kind: "Loading" },
		{ kind: "Ready", detail: { in_logic: 4, goal: true } },
	])
		expect(SlotLogic.parse(logic)).toEqual(logic);
	for (const why of [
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
	])
		for (const detail of [null, "x"]) {
			const logic = { kind: "Unavailable", detail: { why, detail } };
			expect(SlotLogic.parse(logic)).toEqual(logic);
		}
	expect(SlotRow.parse({ ...row, logic: null }).logic).toBeNull();
	const detail = {
		name: "P1",
		game: "G",
		logic: { kind: "Ready", detail: { in_logic: 1, goal: false } },
		goal_status: 30,
		options_from_yaml: true,
		uses_yaml: true,
		muted: true,
		items: [{ name: "Potion", count: 2 }],
		missing: [
			{ id: 3, name: "Cave", region: "Underground", in_logic: true },
			{ id: 4, name: "Route", region: null, in_logic: null },
		],
		done: [{ id: 5, name: "Summit", region: "Mountain" }],
		recent: [{ name: "Potion", sender: null, flags: 1, time: 8 }],
	};
	expect(SlotDetail.parse(detail)).toEqual(detail);
	const { goal_status: _g, ...noGoal } = detail;
	const { options_from_yaml: _o, ...noOptions } = detail;
	const { uses_yaml: _y, ...noYaml } = detail;
	const { done: _d, ...noDone } = detail;
	const { recent: _r, ...noRecent } = detail;
	for (const wrong of [noGoal, noOptions, noYaml, noDone, noRecent])
		expect(SlotDetail.safeParse(wrong).success).toBe(false);
});

test("logic and slot detail schemas reject wrong kinds", () => {
	for (const logic of [
		{ kind: "Bogus" },
		{ kind: "Ready" },
		{ kind: "Ready", detail: { in_logic: 1 } },
		{ kind: "Unavailable" },
		{ kind: "Unavailable", detail: { why: "crash" } },
		{ kind: "Unavailable", detail: { why: "bogus", detail: null } },
	])
		expect(SlotLogic.safeParse(logic).success, JSON.stringify(logic)).toBe(
			false,
		);
	const { logic: _, ...noLogic } = row;
	expect(SlotRow.safeParse(noLogic).success).toBe(false);
	const location = SlotDetail.shape.missing.element;
	expect(location.safeParse({ id: 3, name: "Cave" }).success).toBe(false);
});

/** The mock's overview, checked, and the logic of its rows by name. */
async function mockLogic(params: string) {
	const mock = createMock(
		new URLSearchParams(`mockRooms=1&mockActive=1&${params}`),
	);
	const logic = async () => {
		const o = Overview.parse(await mock.handle("get_overview", {}));
		return Object.fromEntries(o.slots.map((r) => [r.name, r.logic]));
	};
	const slot = async (name: string) =>
		SlotDetail.parse(await mock.handle("get_slot", { name }));
	return { mock, logic, slot };
}
const ready = (in_logic: number, goal: boolean) => ({
	kind: "Ready",
	detail: { in_logic, goal },
});

test("mock logic: your slots are Ready, the first one's grows with ticks, others null", async () => {
	const { mock, logic, slot } = await mockLogic("");
	const first = await logic();
	expect(first.Gravi_Emerald).toEqual(ready(5, false));
	expect(first.Gravi_Zelda).toEqual(ready(3, true));
	expect(first.Ash).toBeNull();
	mock.tick();
	const second = await logic();
	expect(second.Gravi_Emerald).toEqual(ready(6, false));
	expect(second.Gravi_Zelda).toEqual(ready(3, true));

	for (const [name, count] of [
		["Gravi_Emerald", 6],
		["Gravi_Zelda", 3],
	] as const) {
		const { missing, items } = await slot(name);
		expect(items.length).toBeGreaterThan(0);
		expect(missing.filter((x) => x.in_logic)).toHaveLength(count);
		expect(missing.some((x) => x.in_logic === false)).toBe(true);
		expect(missing.some((x) => x.region)).toBe(true);
		expect(missing.some((x) => x.region === null)).toBe(true);
		const names = missing.map((x) => x.name);
		expect(names).toEqual([...names].sort());
	}

	expect(await mock.handle("get_slot", { name: "Ash" })).toBeNull();
	await mock.handle("disconnect_room", {});
	expect(await mock.handle("get_slot", { name: "Gravi_Emerald" })).toBeNull();
});

test("mock: a check that gets done moves from missing to done, like the overview's count", async () => {
	const { mock, slot } = await mockLogic("");
	const read = async (name = "Gravi_Zelda") => {
		const { missing, done } = await slot(name);
		const o = Overview.parse(mock.overview());
		const row = o.slots.find((r) => r.name === name);
		expect(done).toHaveLength(row?.checked ?? -1);
		expect(done.length + missing.length).toBe(row?.total);
		const ids = [...missing, ...done].map((x) => x.id);
		expect(new Set(ids).size).toBe(ids.length);
		const names = done.map((x) => x.name);
		expect(names).toEqual([...names].sort());
		return { missing, done };
	};
	expect((await read("Gravi_Emerald")).done).toEqual([]);
	const before = await read();
	expect(before.done).toHaveLength(7);
	expect(before.done.every((x) => x.region)).toBe(true);
	mock.tick();
	const after = await read();
	const { in_logic, ...moved } = before.missing[0];
	expect(in_logic).toBe(true);
	expect(after.missing.map((x) => x.id)).toEqual(
		before.missing.slice(1).map((x) => x.id),
	);
	expect(after.done).toHaveLength(8);
	expect(after.done).toContainEqual(moved);

	// Some are never done.
	for (let i = 0; i < 40; i++) mock.tick();
	expect((await read()).missing).toHaveLength(6);

	// Without a ready logic Rust knows no region.
	const none = await mockLogic("mockLogic=stopped");
	const { done } = await none.slot("Gravi_Zelda");
	expect(done).toHaveLength(7);
	expect(done.every((x) => x.region === null)).toBe(true);
});

test("mock: the 5 newest items, the first being the overview's, are among all of them", async () => {
	const { mock, slot } = await mockLogic("");
	const total = (items: SlotDetail["items"]) =>
		items.reduce((n, x) => n + x.count, 0);
	const before = await slot("Gravi_Emerald");
	expect(before.recent).toHaveLength(5);
	expect(before.recent.some((x) => x.sender === null)).toBe(true);
	// The 11th send is the first to Gravi_Emerald.
	for (let i = 0; i < 11; i++) mock.tick();
	const { recent, items } = await slot("Gravi_Emerald");
	expect(recent[0]).toMatchObject({ name: "Rupee", sender: "Lucas" });
	expect(recent[0].time).toBeGreaterThan(0);
	expect(recent.slice(1)).toEqual(before.recent.slice(0, 4));
	expect(total(items)).toBe(total(before.items) + 1);
	expect(Overview.parse(mock.overview()).slots[0].last_item).toEqual(recent[0]);
	const names = items.map((x) => x.name);
	expect(names).toEqual([...names].sort());
	for (const x of recent) expect(names).toContain(x.name);
});

test("mockLogic=Loading or a reason: your first slot only, or all yours if the helper can't run", async () => {
	const everySlot = [
		"no_archipelago",
		"not_set_up",
		"no_tracker",
		"no_start",
		"stopped",
	];
	for (const value of ["Loading", ...LogicWhy.options]) {
		const { logic, slot } = await mockLogic(`mockLogic=${value}`);
		const want =
			value === "Loading"
				? { kind: "Loading" }
				: { kind: "Unavailable", detail: { why: value, detail: null } };
		const { Gravi_Emerald, Gravi_Zelda } = await logic();
		expect(Gravi_Emerald).toEqual(want);
		expect(Gravi_Zelda, value).toEqual(
			everySlot.includes(value) ? want : ready(3, true),
		);
		const { logic: same, missing } = await slot("Gravi_Emerald");
		expect(same).toEqual(want);
		expect(missing.every((x) => x.in_logic === null)).toBe(true);
	}
	const { logic } = await mockLogic("mockLogic=bogus");
	expect((await logic()).Gravi_Emerald).toEqual(ready(5, false));
});

test("mock retry_logic: loading until the next tick, then what is set up allows", async () => {
	const none = (why: string, detail: string | null = null) => ({
		kind: "Unavailable",
		detail: { why, detail },
	});
	const loading = { kind: "Loading" };

	const one = await mockLogic("mockLogic=crash&mockDetail=boom");
	expect((await one.logic()).Gravi_Emerald).toEqual(none("crash", "boom"));
	expect(await one.mock.handle("retry_logic", {})).toBeNull();
	expect((await one.logic()).Gravi_Emerald).toEqual(loading);
	expect((await one.logic()).Gravi_Zelda).toEqual(ready(3, true));
	one.mock.tick();
	expect((await one.logic()).Gravi_Emerald).toEqual(ready(6, false));

	const again = await mockLogic("mockLogic=stopped&mockRetry=fail");
	await again.mock.handle("retry_logic", {});
	expect((await again.logic()).Gravi_Zelda).toEqual(loading);
	again.mock.tick();
	expect((await again.logic()).Gravi_Zelda).toEqual(none("stopped"));

	// Set up and chosen in Settings, one thing missing after the other.
	const setup = await mockLogic("mockLogic=no_archipelago");
	const { mock } = setup;
	const { path } = (await mock.handle("choose_archipelago", {})) as LogicSetup;
	mock.tick();
	expect((await setup.logic()).Gravi_Emerald).toEqual(none("not_set_up"));
	await mock.handle("set_up_helper", { path });
	mock.tick();
	expect((await setup.logic()).Gravi_Emerald).toEqual(none("no_tracker"));
	mock.installTracker();
	await mock.handle("retry_logic", {});
	mock.tick();
	expect((await setup.logic()).Gravi_Emerald?.kind).toBe("Ready");
});

test("mock choose_slot_yaml: each mockYaml in turn, and the last one again", async () => {
	const { mock, logic, slot } = await mockLogic(
		"mockLogic=needs_yaml&mockYaml=cancel,too_large,gone,ok",
	);
	mockIPC((cmd, args) => mock.handle(cmd, args));
	const choose = () => chooseSlotYaml("Gravi_Emerald");
	const refused = (error: YamlError) => ({ ok: false, error });
	const before = await slot("Gravi_Emerald");
	expect(before.uses_yaml).toBe(false);
	expect(await choose()).toEqual({ ok: true, value: false });
	expect(await choose()).toEqual(
		refused({ kind: "Refused", detail: "too_large" }),
	);
	expect(await choose()).toEqual(refused({ kind: "NotRunning" }));
	expect(await slot("Gravi_Emerald")).toEqual(before);

	expect(await choose()).toEqual({ ok: true, value: true });
	expect((await logic()).Gravi_Emerald).toEqual({ kind: "Loading" });
	mock.tick();
	expect(await slot("Gravi_Emerald")).toMatchObject({
		logic: ready(6, false),
		options_from_yaml: true,
		uses_yaml: true,
	});
	expect((await slot("Gravi_Zelda")).uses_yaml).toBe(false);
	// Chosen again with logic: it stays meanwhile.
	expect(await choose()).toEqual({ ok: true, value: true });
	expect((await logic()).Gravi_Emerald).toEqual(ready(6, false));
	expect(await chooseSlotYaml("Ash")).toEqual(refused({ kind: "NotRunning" }));
});

test("mockGoalDone and mockYamlOptions change your first slot only", async () => {
	const { slot } = await mockLogic("mockGoalDone=1&mockYamlOptions=1");
	const first = await slot("Gravi_Emerald");
	expect([first.goal_status, first.options_from_yaml]).toEqual([30, true]);
	const other = await slot("Gravi_Zelda");
	expect([other.goal_status, other.options_from_yaml]).toEqual([20, false]);
});

test("mock set_slot_muted checks like Rust and survives a reload", async () => {
	const state = seedMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const mock = createMock(new URLSearchParams(), state);
	const muted = async (name: string, m = mock) =>
		SlotDetail.parse(await m.handle("get_slot", { name })).muted;
	const mute = (name: string, muted: boolean) =>
		mock.handle("set_slot_muted", { name, muted }).catch((e) => e);
	const runner = Overview.parse(await mock.handle("get_overview", {})).runner;

	expect(await muted("Gravi_Emerald")).toBe(false);
	expect(await mute("Gravi_Emerald", true)).toBeNull();
	// No restart.
	expect(Overview.parse(mock.tick()).runner).toBe(runner);
	expect(await mute("Ash", true)).toBe("unknown slot Ash");
	expect(await muted("Gravi_Emerald")).toBe(true);
	expect(await muted("Gravi_Zelda")).toBe(false);

	const reloaded = createMock(
		new URLSearchParams(),
		JSON.parse(JSON.stringify(state)),
	);
	expect(await muted("Gravi_Emerald", reloaded)).toBe(true);
	expect(await muted("Gravi_Zelda", reloaded)).toBe(false);

	await mock.handle("disconnect_room", {});
	expect(await mute("Gravi_Emerald", false)).toBe("no active room");
});

test("ChatPart rejects a part without text", () => {
	expect(ChatPart.safeParse({ kind: "text", text: "x" }).success).toBe(true);
	expect(ChatPart.safeParse({ kind: "text" }).success).toBe(false);
});

test("mock chat covers every kind and parses", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const chat = ChatEntry.array().parse(await mock.handle("get_chat", {}));
	expect(new Set(chat.map((e) => e.line.kind))).toEqual(
		new Set([
			"ItemSend",
			"Hint",
			"Join",
			"Part",
			"Chat",
			"ServerChat",
			"Countdown",
			"CommandResult",
			"Goal",
		]),
	);
	expect(new Set(chat.flatMap((e) => e.line.parts.map((p) => p.kind)))).toEqual(
		new Set(["text", "player", "item", "location", "entrance", "hint_status"]),
	);
	// A self-find is in the seed.
	expect(
		chat.some(
			(e) => e.line.item_send && e.line.item_send[0] === e.line.item_send[1],
		),
	).toBe(true);

	// Each tick adds one ItemSend and sets its sender's last_sent; self-finds count.
	for (let i = 0; i < 3; i++) {
		const o = Overview.parse(mock.tick());
		const after = ChatEntry.array().parse(await mock.handle("get_chat", {}));
		const last = after[after.length - 1].line;
		expect(after).toHaveLength(chat.length + i + 1);
		expect(last.kind).toBe("ItemSend");
		const sender = o.slots[(last.item_send?.[0] ?? 0) - 1];
		expect(sender.last_sent).not.toBeNull();
	}
	expect(Overview.parse(mock.tick()).chat_slot).toBe("Gravi_Emerald");
});

test("mock names the room and gives your slots' newest item like Rust", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const read = () => Overview.parse(mock.overview());
	const items = () =>
		Object.fromEntries(read().slots.map((r) => [r.name, r.last_item]));
	expect(read().room_name).toBe("Room 1");
	expect(items()).toMatchObject({
		Gravi_Emerald: { name: "Surf", sender: "Ash", time: null },
		Gravi_Zelda: { name: "Bow", sender: "Gravi_Zelda", time: null },
		Ash: null,
	});

	// The 12th send goes from the first slot to itself, the 13th from the second to the third.
	for (let i = 0; i < 12; i++) mock.tick();
	const got = items().Gravi_Emerald;
	expect(got).toMatchObject({ name: "Rupee", sender: "Gravi_Emerald" });
	expect(got?.time).toBeGreaterThan(0);
	mock.tick();
	expect(items()).toMatchObject({ Gravi_Emerald: got, Ash: null });

	// A rename restarts the active room: the item is a replayed one then.
	const { id: _, ...room } = RoomEdit.parse(
		await mock.handle("get_room", { id: "room-1" }),
	);
	const input = { ...room, name: "Friday", password: { kind: "Keep" } };
	await mock.handle("update_room", { id: "room-1", input });
	expect(read().room_name).toBe("Friday");
	expect(items().Gravi_Emerald).toEqual({ ...got, time: null });
});

/** What each chat line says and which of your slots it is about. */
const chatOf = async (mock: ReturnType<typeof createMock>) =>
	ChatEntry.array()
		.parse(await mock.handle("get_chat", {}))
		.map((e) => [
			e.line.kind,
			e.line.parts.map((p) => p.text).join(""),
			e.slots,
		]);

test("mock chat lines name your slots they are about, like Rust's concerned", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const chat = await chatOf(mock);
	expect(chat.map(([kind, , slots]) => [kind, slots])).toEqual([
		["Join", []],
		["ItemSend", ["Gravi_Emerald"]],
		["ItemSend", ["Gravi_Zelda"]],
		["ItemSend", []],
		["Hint", ["Gravi_Emerald"]],
		["Chat", []],
		["ServerChat", []],
		["Countdown", []],
		["CommandResult", ["Gravi_Emerald"]],
		["Goal", []],
		["Part", []],
	]);
	// The 12th send goes from the first slot to itself, the 13th from the second to the third.
	for (let i = 0; i < 13; i++) mock.tick();
	expect((await chatOf(mock)).slice(-2).map((l) => l[2])).toEqual([
		["Gravi_Emerald"],
		["Gravi_Zelda"],
	]);

	// With more of your slots: both ends of an item, sorted, and who reached a goal.
	const five = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockMine=5"),
	);
	const slots = (await chatOf(five)).map((l) => l[2]);
	expect(slots[1]).toEqual(["Ash", "Gravi_Emerald"]);
	expect(slots[9]).toEqual(["Brock"]);
});

test("mock send_chat echoes, answers the sending slot and validates like Rust", async () => {
	const mock = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockMine=4"),
	);
	const send = (slot: string, text: string) =>
		mock.handle("send_chat", { slot, text }).catch((e) => e);
	const before = (await chatOf(mock)).length;
	expect(await send("Gravi_Emerald", "  !hint Surf ")).toBeNull();
	expect(await send("Gravi_Zelda", "!hint")).toBeNull();
	expect(await send("Gravi_Emerald", "!hint")).toBeNull();
	const sent = [
		["Chat", "Gravi_Emerald: !hint Surf", []],
		["CommandResult", "Mock reply to !hint Surf", ["Gravi_Emerald"]],
		["Chat", "Gravi_Zelda: !hint", []],
		[
			"CommandResult",
			"A hint costs 6 points. You have 2 points.",
			["Gravi_Zelda"],
		],
		["Chat", "Gravi_Emerald: !hint", []],
		[
			"CommandResult",
			"A hint costs 5 points. You have 12 points.",
			["Gravi_Emerald"],
		],
	];
	expect((await chatOf(mock)).slice(before)).toEqual(sent);
	for (const bad of ["", "   ", "a\nb", "x".repeat(2001)])
		expect(await send("Gravi_Emerald", bad)).toBe("Invalid");
	// Not yours, not in the room, yours but reconnecting.
	for (const slot of ["Brock", "nobody", "Misty"])
		expect(await send(slot, "hi")).toBe("NotConnected");
	expect(await chatOf(mock)).toHaveLength(before + sent.length);
	expect(await send("Gravi_Emerald", "x".repeat(2000))).toBeNull();

	// Only the chat slot is down.
	const down = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockChatDown=1"),
	);
	const hi = (slot: string) =>
		down.handle("send_chat", { slot, text: "hi" }).catch((e) => e);
	expect(await hi("Gravi_Emerald")).toBe("NotConnected");
	expect(await hi("Gravi_Zelda")).toBeNull();
	const o = Overview.parse(await down.handle("get_overview", {}));
	expect(o.slots.find((r) => r.name === o.chat_slot)?.state.kind).toBe(
		"Reconnecting",
	);
	const none = createMock(new URLSearchParams("mockRooms=1"));
	expect(await none.handle("get_chat", {})).toEqual([]);
	expect(
		await none
			.handle("send_chat", { slot: "Gravi_Emerald", text: "hi" })
			.catch((e) => e),
	).toBe("NotConnected");
});

test("mock hints: both directions, found and unfound, points, cost and stuck", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const o = Overview.parse(await mock.handle("get_overview", {}));
	const mine = (n: string) => ["Gravi_Emerald", "Gravi_Zelda"].includes(n);
	const forYou = o.hints.filter((h) => mine(h.receiving));
	const against = o.hints.filter((h) => mine(h.finding));
	for (const hs of [forYou, against]) {
		expect(hs.some((h) => h.found)).toBe(true);
		expect(hs.some((h) => !h.found)).toBe(true);
	}
	expect(o.hints.every((h) => mine(h.receiving) || mine(h.finding))).toBe(true);
	expect(o.hints.some((h) => mine(h.receiving) && mine(h.finding))).toBe(true);
	expect(o.hints.some((h) => h.entrance)).toBe(true);
	expect(o.hints.some((h) => ![0, 40].includes(h.status))).toBe(true);
	// Like Rust: unfound first.
	const found = o.hints.map((h) => h.found);
	expect(found).toEqual([...found].sort());
	const points = Object.fromEntries(
		o.slots.map((r) => [r.name, [r.hint_points, r.hint_cost]]),
	);
	expect(points.Gravi_Emerald).toEqual([12, 5]);
	expect(points.Gravi_Zelda).toEqual([2, 6]);
	expect(points.Ash).toEqual([null, null]);
	expect(o.slots.some((r) => r.stuck)).toBe(false);

	const none = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockHints=0"),
	);
	expect(Overview.parse(await none.handle("get_overview", {})).hints).toEqual(
		[],
	);

	const stuck = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockLogic=Stuck"),
	);
	stuck.tick();
	const so = Overview.parse(stuck.tick());
	expect(so.slots[0].logic).toMatchObject({
		kind: "Ready",
		detail: { in_logic: 0 },
	});
	expect(so.slots.filter((r) => r.stuck).map((r) => r.name)).toEqual([
		"Gravi_Emerald",
	]);
});

test("mock get_hint_names and request_hint check like Rust", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const names = HintNames.parse(
		await mock.handle("get_hint_names", { name: "Gravi_Emerald" }),
	);
	expect(names.items).toContain("Surf");
	expect(names.locations).toContain("Route 110 - Item 1");
	expect(names.items).toEqual([...names.items].sort());
	expect(names.locations).toEqual([...names.locations].sort());
	const zelda = HintNames.parse(
		await mock.handle("get_hint_names", { name: "Gravi_Zelda" }),
	);
	expect(zelda.items).not.toContain("Surf");
	expect(await mock.handle("get_hint_names", { name: "Ash" })).toBeNull();

	const ask = (name: string, kind: string, target: string) =>
		mock.handle("request_hint", { name, kind, target }).catch((e) => e);
	const view = async () =>
		Overview.parse(await mock.handle("get_overview", {}));
	expect(await ask("Gravi_Emerald", "Item", "Surf")).toBeNull();
	let o = await view();
	expect(o.slots[0].hint_points).toBe(7);
	expect(
		o.hints.filter(
			(h) => h.receiving === "Gravi_Emerald" && h.item === "Surf" && !h.found,
		),
	).toHaveLength(1);
	expect(
		await ask("Gravi_Emerald", "Location", "Route 110 - Item 1"),
	).toBeNull();
	o = await view();
	expect(o.slots[0].hint_points).toBe(2);
	expect(
		o.hints.filter(
			(h) =>
				h.finding === "Gravi_Emerald" &&
				h.location === "Route 110 - Item 1" &&
				!h.found,
		),
	).toHaveLength(1);
	expect(await ask("Gravi_Emerald", "Item", "Surf")).toBe("NotEnoughPoints");
	expect(await ask("Gravi_Zelda", "Item", "Hookshot")).toBe("NotEnoughPoints");
	expect(await ask("Gravi_Zelda", "Item", "Surf")).toBe("UnknownName");
	expect(await ask("Gravi_Zelda", "Location", "Hookshot")).toBe("UnknownName");
	expect(await ask("Gravi_Emerald", "Item", "surf")).toBe("UnknownName");
	expect(await ask("Ash", "Item", "Surf")).toBe("UnknownSlot");
	expect(mock.calls.some((c) => c.cmd === "send_chat")).toBe(false);

	const down = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockChatDown=1"),
	);
	expect(
		await down
			.handle("request_hint", {
				name: "Gravi_Emerald",
				kind: "Item",
				target: "Surf",
			})
			.catch((e) => e),
	).toBe("NotConnected");
	const noRoom = createMock(new URLSearchParams("mockRooms=1"));
	expect(
		await noRoom
			.handle("request_hint", {
				name: "Gravi_Emerald",
				kind: "Item",
				target: "Surf",
			})
			.catch((e) => e),
	).toBe("NotConnected");
	expect(
		await noRoom.handle("get_hint_names", { name: "Gravi_Emerald" }),
	).toBeNull();
});

test("hint wrappers call get_hint_names and request_hint", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	expect((await getHintNames("Gravi_Emerald"))?.items).toContain("Surf");
	expect(await getHintNames("Ash")).toBeNull();
	expect(await requestHint("Gravi_Emerald", "Item", "Surf")).toEqual({
		ok: true,
		value: null,
	});
	expect(await requestHint("Gravi_Zelda", "Location", "Nowhere")).toEqual({
		ok: false,
		error: "UnknownName",
	});
	expect(calls).toEqual([
		["get_hint_names", { name: "Gravi_Emerald" }],
		["get_hint_names", { name: "Ash" }],
		["request_hint", { name: "Gravi_Emerald", kind: "Item", target: "Surf" }],
		[
			"request_hint",
			{ name: "Gravi_Zelda", kind: "Location", target: "Nowhere" },
		],
	]);
});

test("mock web tracker rows, banner and room pages", async () => {
	const mock = createMock(
		new URLSearchParams(
			"mockRooms=1&mockActive=1&mockWebTracker=1&mockBanner=WebTrackerUnavailable",
		),
	);
	const o = Overview.parse(await mock.handle("get_overview", {}));
	expect(o.banner).toBe("WebTrackerUnavailable");
	for (const r of o.slots) expect(r.state.kind === "WebTracker").toBe(!r.mine);

	const page = (url: string) =>
		mock.handle("resolve_room_page", { url }).catch((e) => e);
	expect(RoomPage.parse(await page("https://h/room/abc"))).toEqual({
		web_tracker: {
			base: "https://archipelago.gg",
			room_id: "MOCKROOM",
			tracker_id: "MOCKTRACKER",
		},
		server: "archipelago.gg:38282",
	});
	expect(RoomPage.parse(await page("https://h/tracker/abc"))).toEqual({
		web_tracker: {
			base: "https://archipelago.gg",
			room_id: null,
			tracker_id: "MOCKTRACKER",
		},
		server: null,
	});
	expect(await page("https://h/room/notfound")).toBe("NotFound");
	expect(await page("https://offline/room/x")).toBe("Unreachable");
	expect(await page("http://h/room/x")).toBe("InvalidUrl");
});

test("mock: a saved room's web tracker drives the other rows", async () => {
	const mock = createMock(new URLSearchParams());
	const save = async (web_tracker: unknown) => {
		await mock.handle("save_room", {
			input: {
				name: "x",
				server: "h:1",
				known_slot: "Gravi_Emerald",
				seed_name: "S",
				my_slots: ["Gravi_Emerald"],
				slots: [
					{ slot: 1, name: "Gravi_Emerald", game: "g" },
					{ slot: 2, name: "Ash", game: "g" },
				],
				web_tracker,
			},
		});
		const o = Overview.parse(await mock.handle("get_overview", {}));
		return o.slots.map((r) => r.state.kind);
	};
	expect(await save(null)).toEqual(["Connected", "Connected"]);
	expect(
		await save({ base: "https://h", room_id: null, tracker_id: "T" }),
	).toEqual(["Connected", "WebTracker"]);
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
	expect(await getChat()).toEqual([]); // the saved room is connected: a new chat
	// It was saved with no slots, so none is connected.
	expect(await sendChat("Gravi_Emerald", "hi")).toEqual({
		ok: false,
		error: "NotConnected",
	});
	expect(await resolveRoomPage("https://h/room/x")).toMatchObject({ ok: true });
	expect(await resolveRoomPage("http://h")).toEqual({
		ok: false,
		error: "InvalidUrl",
	});

	expect(calls.map(([cmd]) => cmd)).toEqual([
		"list_rooms",
		"get_overview",
		"activate_room",
		"disconnect_room",
		"probe_room",
		"save_room",
		"delete_room",
		"get_chat",
		"send_chat",
		"resolve_room_page",
		"resolve_room_page",
	]);
	expect(calls[2][1]).toEqual({ id: "room-1" });
	expect(calls[4][1]).toEqual({
		server: "h:1",
		password: "",
		slot: "Gravi_Emerald",
	});
	expect(calls[5][1]).toMatchObject({ input: { known_slot: "Gravi_Emerald" } });
	expect(calls[6][1]).toEqual({ id: "room-1" });
	expect(calls[8][1]).toEqual({ slot: "Gravi_Emerald", text: "hi" });
	expect(calls[9][1]).toEqual({ url: "https://h/room/x" });
});

test("getSlot calls get_slot, null for others' slots", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	expect((await getSlot("Gravi_Emerald"))?.logic.kind).toBe("Ready");
	expect(await getSlot("Ash")).toBeNull();
	expect(calls).toEqual([
		["get_slot", { name: "Gravi_Emerald" }],
		["get_slot", { name: "Ash" }],
	]);
});

test("setSlotMuted sends its arguments and rejects when the command fails", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	const name = "Gravi_Emerald";
	await setSlotMuted(name, true);
	expect(calls).toEqual([["set_slot_muted", { name, muted: true }]]);

	const failing = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockSetPrefsError=1"),
	);
	mockIPC((cmd, args) => failing.handle(cmd, args));
	const before = await getSlot(name);
	await expect(setSlotMuted(name, true)).rejects.toBe(
		"mock: set_slot_muted failed",
	);
	expect(await getSlot(name)).toEqual(before);
});

test("setLocale sends the locale and rejects when the command fails", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams());
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	await setLocale("en");
	await setLocale("fr");
	expect(calls).toEqual([
		["set_locale", { locale: "en" }],
		["set_locale", { locale: "fr" }],
	]);

	const failing = createMock(new URLSearchParams("mockLocaleError=1"));
	mockIPC((cmd, args) => failing.handle(cmd, args));
	await expect(setLocale("en")).rejects.toBe("mock: set_locale failed");
});

const ALL_ON: NotifyTypes = {
	unlocked: true,
	unstuck: true,
	hint: true,
	goal_achievable: true,
	goal_reached: true,
};

test("notification types are all on, then as last saved, even after a reload", async () => {
	const calls: [string, unknown][] = [];
	const params = new URLSearchParams();
	const state = seedMock(params);
	const mock = createMock(params, state);
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	expect(await getNotifyTypes()).toEqual(ALL_ON);
	const types = { ...ALL_ON, hint: false };
	await setNotifyTypes(types);
	expect(await getNotifyTypes()).toEqual(types);
	expect(calls[1]).toEqual(["set_notify_types", { types }]);

	const reloaded = createMock(params, JSON.parse(JSON.stringify(state)));
	mockIPC((cmd, args) => reloaded.handle(cmd, args));
	expect(await getNotifyTypes()).toEqual(types);
	expect(NotifyTypes.safeParse({ ...ALL_ON, hint: undefined }).success).toBe(
		false,
	);
});

test("getNotifyTypes and setNotifyTypes reject when their command fails", async () => {
	const failing = createMock(new URLSearchParams("mockSetPrefsError=1"));
	mockIPC((cmd, args) => failing.handle(cmd, args));
	await expect(setNotifyTypes({ ...ALL_ON, hint: false })).rejects.toBe(
		"mock: set_notify_types failed",
	);
	expect(await getNotifyTypes()).toEqual(ALL_ON);

	const unread = createMock(new URLSearchParams("mockGetPrefsError=1"));
	mockIPC((cmd, args) => unread.handle(cmd, args));
	await expect(getNotifyTypes()).rejects.toBe("mock: get_notify_types failed");
});

test("system notes are off, then as last saved, even after a reload, and can fail", async () => {
	const params = new URLSearchParams();
	const state = seedMock(params);
	const mock = createMock(params, state);
	mockIPC((cmd, args) => mock.handle(cmd, args));
	expect(await getSystemNotes()).toBe(false);
	await setSystemNotes(true);
	expect(await getSystemNotes()).toBe(true);

	const reloaded = createMock(params, JSON.parse(JSON.stringify(state)));
	mockIPC((cmd, args) => reloaded.handle(cmd, args));
	expect(await getSystemNotes()).toBe(true);

	const failing = createMock(new URLSearchParams("mockSetPrefsError=1"));
	mockIPC((cmd, args) => failing.handle(cmd, args));
	await expect(setSystemNotes(true)).rejects.toBe(
		"mock: set_system_notes failed",
	);
	expect(await getSystemNotes()).toBe(false);
});

test("setNotifyTypes calls are sent one at a time, in order, past a failed one", async () => {
	const sent: { types: unknown; end: (error?: string) => void }[] = [];
	mockIPC(
		(_, args) =>
			new Promise<void>((resolve, reject) => {
				const { types } = args as { types: unknown };
				sent.push({ types, end: (e) => (e ? reject(e) : resolve()) });
			}),
	);
	const first = { ...ALL_ON, hint: false };
	const second = { ...first, unlocked: false };
	const a = setNotifyTypes(first);
	const b = setNotifyTypes(second);
	await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
	await new Promise((r) => setTimeout(r));
	expect(sent.map((c) => c.types)).toEqual([first]);
	sent[0].end("disk full");
	await expect(a).rejects.toBe("disk full");
	await vi.waitFor(() =>
		expect(sent.map((c) => c.types)).toEqual([first, second]),
	);
	sent[1].end();
	await b;
});

test("sendChat resolves null when sent", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args));
	expect(await sendChat("Gravi_Zelda", "hello")).toEqual({
		ok: true,
		value: null,
	});
	const chat = await getChat();
	expect(chat[chat.length - 1].line.parts[0].text).toBe("Gravi_Zelda: hello");
});

test("sendChat errors come back as typed results", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args));
	expect(await getChat()).toEqual([]); // no active room
	expect(await sendChat("Gravi_Emerald", "hi")).toEqual({
		ok: false,
		error: "NotConnected",
	});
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

test("onChat delivers only new lines", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });
	const seed = await getChat();
	const got: ChatEvent[] = [];
	const unlisten = await onChat((e) => got.push(e));
	await mock.emitTick();
	await mock.emitChat(); // nothing new
	unlisten();
	expect(got).toHaveLength(1);
	expect(got[0].runner).toBe(Overview.parse(mock.tick()).runner);
	expect(got[0].lines.map((e) => e.id)).toEqual([seed[seed.length - 1].id + 1]);
});

test("RoomNote accepts the Rust serde shape, and nothing else", () => {
	// Same JSON as app.rs `RoomNote`.
	const n = {
		room: "r1",
		id: 1_798_761_600_001,
		time: 1_798_761_600_000,
		kind: "hint",
		slot: "P1",
		title: "P1",
		body: "New hint: Hookshot is in P2's world\n1 new check",
		read: false,
	};
	expect(RoomNote.parse(n)).toEqual(n);
	const ofNone = { ...n, room: null, kind: "keyring", slot: null, body: "" };
	expect(RoomNote.parse(ofNone)).toEqual(ofNone);
	expect(RoomNote.safeParse({ ...n, kind: "other" }).success).toBe(false);
	expect(RoomNote.safeParse({ ...n, read: undefined }).success).toBe(false);
});

test("mock notes: seeded for the first room, read like Rust, kept over a reload", async () => {
	const params = new URLSearchParams("mockRooms=2&mockActive=1&mockNotes=12");
	const state = seedMock(params);
	const mock = createMock(params, state);
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });
	const seeded = await getNotes();
	expect(seeded).toHaveLength(12);
	expect(seeded.map((n) => n.id)).toEqual(
		seeded.map((n) => n.id).sort((a, b) => b - a),
	);
	expect(new Set(seeded.map((n) => n.kind))).toEqual(
		new Set(["checks", "hint", "goal"]),
	);
	expect(seeded.filter((n) => !n.read)).toHaveLength(6);
	const texts = seeded.map((n) => `${n.title} | ${n.body}`);
	expect(texts).toContain(
		"Gravi_Zelda | New hint: Hookshot is in Zelda's world",
	);
	expect(texts).toContain("<b>Kirby</b> reached their goal | Pokemon Emerald");

	const got: RoomNote[] = [];
	const unlisten = await onNote((n) => got.push(n));
	const added = await mock.emitNote({ title: "Mine" });
	unlisten();
	expect(got).toEqual([added]);
	expect(added).toMatchObject({ room: "room-1", title: "Mine", read: false });

	await readNotes([added.id, 1]);
	const reloaded = createMock(params, JSON.parse(JSON.stringify(state)));
	mockIPC((cmd, args) => reloaded.handle(cmd, args));
	expect(await getNotes()).toEqual([{ ...added, read: true }, ...seeded]);

	await activateRoom("room-2");
	expect(await getNotes()).toEqual([]);
});

test("mock delete tells of a password left in the keyring", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=2&mockNoKeyring=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });
	const got: RoomNote[] = [];
	const unlisten = await onNote((n) => got.push(n));
	await deleteRoom("room-1");
	// room-2 has no password, so there is no keyring entry to lose.
	await deleteRoom("room-2");
	unlisten();
	expect(got).toEqual([
		expect.objectContaining({
			room: null,
			kind: "keyring",
			slot: null,
			title: "Room 1",
			body: "Room deleted, but its password could not be removed from the system keyring.",
			read: false,
		}),
	]);
	// Kept, though its room is gone.
	expect(await getNotes()).toEqual(got);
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

test("RoomEdit rejects a password key", () => {
	const room = {
		id: "r",
		name: "n",
		server: "h:1",
		has_password: true,
		known_slot: "A",
		seed_name: "s",
		team: 0,
		my_slots: ["A"],
		slots: [{ slot: 1, name: "A", game: "G" }],
		web_tracker: null,
	};
	expect(RoomEdit.safeParse(room).success).toBe(true);
	expect(RoomEdit.safeParse({ ...room, password: "pw" }).success).toBe(false);
	expect(SaveError.parse({ kind: "SeedChanged" })).toEqual({
		kind: "SeedChanged",
	});
});

test("room edit wrappers call get_room, update_room and probe with room_id", async () => {
	const mock = createMock(
		new URLSearchParams("mockRooms=2&mockActive=1&mockNoKeyring=1"),
	);
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });

	const room = await getRoom("room-1");
	expect(room).toMatchObject({
		id: "room-1",
		has_password: true,
		known_slot: "Gravi_Emerald",
		seed_name: "SEED1",
	});
	const probe = await probeRoom({
		server: room.server,
		password: "",
		slot: room.known_slot,
		room_id: room.id,
	});
	expect(probe).toMatchObject({ ok: true, value: { seed_name: "SEED1" } });
	expect(
		await probeRoom({
			server: "h:1",
			password: "",
			slot: "othseed",
			room_id: room.id,
		}),
	).toMatchObject({ ok: true, value: { seed_name: "OTHER" } });

	const input = (patch: Partial<UpdateRoomInput>): UpdateRoomInput => ({
		...room,
		name: "Renamed",
		password: { kind: "Keep" },
		...patch,
	});
	expect(await updateRoom("room-1", input({ seed_name: "OTHER" }))).toEqual({
		ok: false,
		error: { kind: "SeedChanged" },
	});
	expect(
		await updateRoom(
			"room-1",
			input({ password: { kind: "Set", detail: "nokeyring" } }),
		),
	).toEqual({ ok: false, error: { kind: "SecretStoreUnavailable" } });
	expect(await updateRoom("room-1", input({ my_slots: [] }))).toMatchObject({
		ok: false,
		error: { kind: "Other" },
	});
	expect((await getRoom("room-1")).name).toBe("Room 1"); // rejections change nothing

	expect(await updateRoom("room-1", input({}))).toEqual({
		ok: true,
		value: null,
	});
	expect(await getNotes()).toEqual([]);
	expect(
		await updateRoom("room-1", input({ password: { kind: "Clear" } })),
	).toEqual({ ok: true, value: null });
	expect(await getNotes()).toMatchObject([
		{ room: null, kind: "keyring", title: "Renamed" },
	]);
	expect(await getRoom("room-1")).toMatchObject({
		name: "Renamed",
		has_password: false,
	});
	// Editing room-2 doesn't activate it.
	await updateRoom("room-2", {
		...(await getRoom("room-2")),
		password: { kind: "Keep" },
	});
	expect((await listRooms()).active).toBe("room-1");

	expect(mock.calls[1].args).toEqual({
		server: room.server,
		password: "",
		slot: "Gravi_Emerald",
		room_id: "room-1",
	});
	for (const c of mock.calls.filter((c) => c.cmd === "get_room"))
		expect(JSON.stringify(c)).not.toContain("password");
});

// Same errors, in the same shapes, as Rust's add_room, edit_room and activate (app.rs).
const SLOT = { slot: 1, name: "A", game: "G" };
const saveInput = (patch: Record<string, unknown>) => ({
	input: {
		name: "n",
		server: "h:1",
		known_slot: "A",
		seed_name: "s",
		my_slots: ["A"],
		slots: [SLOT],
		...patch,
	},
});
test.each([
	[
		"update_room Set with no keyring: the old secret can't be read",
		"mockRooms=1&mockNoKeyring=1",
		"update_room",
		(m: MockState) => ({
			id: "room-1",
			input: {
				...m.rooms[0],
				password: { kind: "Set", detail: "new" },
			},
		}),
		{ kind: "SecretStoreUnavailable" },
	],
	[
		"save_room with a password and no keyring",
		"mockNoKeyring=1",
		"save_room",
		() => saveInput({ password: "pw" }),
		{ kind: "SecretStoreUnavailable" },
	],
	[
		"save_room with no slot ticked",
		"",
		"save_room",
		() => saveInput({ my_slots: [] }),
		{ kind: "Other", detail: "no slot ticked" },
	],
	[
		"activate_room of an unknown id: a plain string",
		"mockRooms=1",
		"activate_room",
		() => ({ id: "zzz" }),
		"unknown room zzz",
	],
])("mock matches Rust: %s", async (_, params, cmd, args, error) => {
	const state = seedMock(new URLSearchParams(params));
	const mock = createMock(new URLSearchParams(params), state);
	const before = JSON.stringify(state);
	expect(await mock.handle(cmd, args(state)).catch((e) => e)).toEqual(error);
	expect(JSON.stringify(state)).toBe(before); // rejections change nothing
});

test("mock save_room with no keyring still saves a room without a password", async () => {
	const mock = createMock(new URLSearchParams("mockNoKeyring=1"));
	expect(await mock.handle("save_room", saveInput({ password: "" }))).toBe(
		"room-1",
	);
});

test("mock update_room of the active room restarts it: new runner, chat from id 0", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=2&mockActive=1"));
	const runner = Overview.parse(await mock.handle("get_overview", {})).runner;
	const room = await mock.handle("get_room", { id: "room-2" });
	await mock.handle("update_room", {
		id: "room-2",
		input: { ...(room as object), password: { kind: "Keep" } },
	});
	expect(Overview.parse(await mock.handle("get_overview", {})).runner).toBe(
		runner,
	); // an inactive room's edit restarts nothing
	const active = await mock.handle("get_room", { id: "room-1" });
	await mock.handle("update_room", {
		id: "room-1",
		input: { ...(active as object), password: { kind: "Keep" } },
	});
	const o = Overview.parse(mock.tick());
	expect(o.runner).toBe(runner + 1);
	const chat = ChatEntry.array().parse(await mock.handle("get_chat", {}));
	expect(chat.map((e) => e.id)).toEqual([0]);
});

test("logic setup schemas accept the Rust serde shapes, and nothing else", () => {
	const setup = {
		path: "/home/p/Archipelago.AppImage",
		version: null,
		chosen: false,
		worlds: "/home/p/.local/share/Archipelago/worlds",
		helper: "Missing",
		tracker: false,
		apworlds: 28,
		players: "/home/p/.local/share/Archipelago/Players",
		yamls: null,
	};
	for (const helper of ["Missing", "Outdated", "Ready"])
		expect(LogicSetup.parse({ ...setup, helper })).toEqual({
			...setup,
			helper,
		});
	expect(LogicSetup.safeParse({ ...setup, helper: "Bogus" }).success).toBe(
		false,
	);
	// Same JSON as app.rs `setup_errors_serialise_as_tagged_kinds`.
	for (const e of [
		{ kind: "NotArchipelago" },
		{ kind: "NotExecutable" },
		{ kind: "Changed" },
		{ kind: "WriteFailed", detail: "why" },
		{ kind: "SaveFailed", detail: "why" },
	])
		expect(LogicSetupError.parse(e)).toEqual(e);
	expect(LogicSetupError.safeParse({ kind: "WriteFailed" }).success).toBe(
		false,
	);
});

test("mock logic setup: ready unless asked, set up and chosen like Rust, kept over a reload", async () => {
	const start = (query: string) => {
		const state = seedMock(new URLSearchParams(query));
		const mock = createMock(new URLSearchParams(), state);
		mockIPC((cmd, args) => mock.handle(cmd, args));
		return { state, mock };
	};
	const ready = { chosen: true, helper: "Ready", tracker: true };

	start("");
	expect(await getLogicSetup()).toMatchObject(ready);
	// Cancelled, or the same file again: nothing changes.
	expect(await chooseArchipelago()).toEqual({
		ok: true,
		value: await getLogicSetup(),
	});

	const { state, mock } = start("mockSetup=found");
	const found = await getLogicSetup();
	expect(found).toMatchObject({
		chosen: false,
		helper: "Missing",
		tracker: false,
	});
	expect(await setUpHelper("/elsewhere")).toEqual({
		ok: false,
		error: { kind: "Changed" },
	});
	expect(await getLogicSetup()).toEqual(found);
	const setUp = { ...found, chosen: true, helper: "Ready" };
	expect(await setUpHelper(found?.path ?? "")).toEqual({
		ok: true,
		value: setUp,
	});
	const reloaded = createMock(
		new URLSearchParams(),
		JSON.parse(JSON.stringify(state)),
	);
	expect(await reloaded.handle("get_logic_setup", {})).toEqual(setUp);
	mock.installTracker();
	expect(await getLogicSetup()).toMatchObject(ready);

	start("mockSetup=none");
	expect(await getLogicSetup()).toBeNull();
	expect(await chooseArchipelago()).toMatchObject({
		ok: true,
		value: { chosen: true, helper: "Missing" },
	});
});

test("mockSetup=error refuses the chosen file and fails the set-up", async () => {
	const mock = createMock(new URLSearchParams("mockSetup=error"));
	mockIPC((cmd, args) => mock.handle(cmd, args));
	const before = await getLogicSetup();
	expect(await chooseArchipelago()).toEqual({
		ok: false,
		error: { kind: "NotArchipelago" },
	});
	expect(await setUpHelper(before?.path ?? "")).toMatchObject({
		ok: false,
		error: { kind: "WriteFailed" },
	});
	expect(await getLogicSetup()).toEqual(before);
});

test("the commands and events are those of app.rs, with the same arguments", () => {
	const read = (path: string) =>
		readFileSync(new URL(path, import.meta.url), "utf8");
	const rust = read("../src-tauri/src/app.rs");
	const page = read("./ipc.ts");
	const names = (text: string, name: RegExp) =>
		[...text.matchAll(name)].map((found) => found[1]).sort();

	const handled = names(
		rust.match(/generate_handler!\[([^\]]*)\]/)?.[1] ?? "",
		/(\w+)/g,
	);
	const inRust: Record<string, string[]> = {};
	for (const [, options, command, params] of rust.matchAll(
		/#\[tauri::command(.*)\]\s+(?:async )?fn (\w+)\(([^)]*)\)/g,
	))
		if (handled.includes(command))
			inRust[command] = names(params, /(\w+): /g)
				.filter((name) => !["app", "state", "window"].includes(name))
				// Tauri's own default.
				.map((name) =>
					options.includes("snake_case")
						? name
						: name.replace(/_(.)/g, (_, c) => c.toUpperCase()),
				);

	const sent = [
		...page.matchAll(
			/\b(?:invoke|call)(?:<\w+>)?\(\s*"(\w+)"(?:,\s*(\{[^}]*\}|args))?/g,
		),
	];
	// All but the one in `call` itself.
	expect(sent).toHaveLength(
		names(page, /\b(invoke|call)(?:<\w+>)?\(/g).length - 1,
	);
	for (const { 1: command, 2: args = "", index } of sent) {
		// `args` is the function's own parameter: its type has the keys.
		const keys =
			args === "args"
				? page.slice(page.lastIndexOf("args: {", index) + 6, index)
				: args;
		expect({
			[command]: names(keys.split("}")[0], /[{,;]\s*(\w+)/g),
		}).toEqual({ [command]: inRust[command] });
	}

	const events = names(page, /\blisten\("(\w+)"/g);
	expect(events).not.toEqual([]);
	expect(names(rust, /\.emit\(\s*"(\w+)"/g)).toEqual(events);
});
