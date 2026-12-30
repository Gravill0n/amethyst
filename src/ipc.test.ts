import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import {
	activateRoom,
	ChatEntry,
	ChatEvent,
	ChatPart,
	chooseArchipelago,
	clickItem,
	clickSection,
	deleteRoom,
	disconnectRoom,
	getChat,
	getHintNames,
	getLogicSetup,
	getNotifyTypes,
	getOverview,
	getPackState,
	getPackUi,
	getRoom,
	getSlot,
	HintError,
	HintNames,
	HintRow,
	LogicSetup,
	LogicSetupError,
	listPacks,
	listRooms,
	NotifyTypes,
	Overview,
	onChat,
	onOverview,
	PackChoice,
	PackInfo,
	PackState,
	PackUi,
	ProbeError,
	packImageUrl,
	probeRoom,
	RoomEdit,
	RoomPage,
	RoomProbe,
	RoomSummary,
	RoomsState,
	requestHint,
	resetOverrides,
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
	setSlotGoal,
	setSlotMuted,
	setSlotPack,
	setUpHelper,
	type UpdateRoomInput,
	updateRoom,
	WebTrackerError,
} from "./ipc.ts";
import { createMock, type MockState, seedMock } from "./mock/ipc.ts";
import { mockPackImage } from "./mock/pack.ts";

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
	last_sent: 7,
	logic: { kind: "Ready", detail: { in_logic: 4, pack: "Mini", errors: 2 } },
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
		runner: 3,
		seed_name: "s",
		banner: "PasswordUnavailable",
		notice: { kind: "PortChanged", detail: { server: "h:2" } },
		chat_slot: "P1",
		slots: [row],
		hints: [hint],
	});
	expect(o.slots[0]).toEqual(row);
	expect(o.hints).toEqual([hint]);
	// Others' rows: no points, no cost.
	expect(
		SlotRow.parse({ ...row, hint_points: null, hint_cost: null }).hint_cost,
	).toBeNull();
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
		}).line.item_send,
	).toEqual([1, 2]);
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
		{ kind: "NoPack", detail: { errors: 1 } },
		{ kind: "Failed", detail: "x" },
		{ kind: "Ready", detail: { in_logic: 4, pack: "Mini", errors: 2 } },
	])
		expect(SlotLogic.parse(logic)).toEqual(logic);
	expect(SlotRow.parse({ ...row, logic: null }).logic).toBeNull();
	const detail = {
		name: "P1",
		game: "G",
		logic: { kind: "NoPack", detail: { errors: 1 } },
		pack: { uid: "u", name: "Mini", version: "1.0", variant: "ap" },
		choice: { kind: "Pack", detail: { uid: "u", variant: "ap" } },
		muted: true,
		goal: { location: "Cave", picked: true, level: null },
		pack_dirs: ["/packs"],
		errors: ["e"],
		items: [{ name: "Potion", count: 2 }],
		missing: [
			{ id: 3, name: "Cave", level: "SequenceBreak" },
			{ id: 4, name: "Route", level: null },
		],
	};
	expect(SlotDetail.parse(detail)).toEqual(detail);
	expect(SlotDetail.parse({ ...detail, goal: null }).goal).toBeNull();
	for (const choice of [{ kind: "Auto" }, { kind: "None" }])
		expect(PackChoice.parse(choice)).toEqual(choice);
	for (const level of [
		"None",
		"Partial",
		"Inspect",
		"SequenceBreak",
		"Normal",
		"Cleared",
	])
		expect(SlotDetail.shape.missing.element.shape.level.parse(level)).toBe(
			level,
		);
	// Plan's list_packs contract (the Rust command comes with Task 25).
	expect(
		PackInfo.parse({
			uid: "u",
			name: "Mini",
			game_name: "G",
			version: "1.0",
			variants: [{ uid: "ap", display_name: "Map" }],
		}).variants[0].display_name,
	).toBe("Map");
});

test("logic and slot detail schemas reject wrong kinds", () => {
	expect(SlotLogic.safeParse({ kind: "Bogus" }).success).toBe(false);
	expect(SlotLogic.safeParse({ kind: "Ready" }).success).toBe(false);
	expect(SlotLogic.safeParse({ kind: "NoPack" }).success).toBe(false);
	expect(
		SlotLogic.safeParse({
			kind: "Ready",
			detail: { in_logic: 1, pack: "P" },
		}).success,
	).toBe(false);
	expect(SlotLogic.safeParse({ kind: "Failed" }).success).toBe(false);
	const { logic: _, ...noLogic } = row;
	expect(SlotRow.safeParse(noLogic).success).toBe(false);
	expect(PackChoice.safeParse({ kind: "Pack" }).success).toBe(false);
	expect(PackChoice.safeParse("auto").success).toBe(false);
	expect(
		SlotDetail.shape.missing.element.shape.level.safeParse("Bogus").success,
	).toBe(false);
});

test("mock logic: Ready grows with ticks, NoPack, others null", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const logic = async () =>
		Object.fromEntries(
			Overview.parse(await mock.handle("get_overview", {})).slots.map((r) => [
				r.name,
				r.logic,
			]),
		);
	const first = await logic();
	expect(first.Gravi_Emerald).toMatchObject({
		kind: "Ready",
		detail: { pack: "Pokémon Emerald AP Tracker", errors: 1 },
	});
	expect(first.Gravi_Zelda).toEqual({ kind: "NoPack", detail: { errors: 0 } });
	expect(first.Ash).toBeNull();
	mock.tick();
	const ready = (l: unknown) =>
		(l as { detail: { in_logic: number } }).detail.in_logic;
	expect(ready((await logic()).Gravi_Emerald)).toBe(
		ready(first.Gravi_Emerald) + 1,
	);

	const emerald = SlotDetail.parse(
		await mock.handle("get_slot", { name: "Gravi_Emerald" }),
	);
	expect(emerald.pack).toMatchObject({
		uid: "ap_emerald",
		variant: "standard",
	});
	expect(emerald.choice).toEqual({ kind: "Auto" });
	// The count is the missing locations at Normal, and every level shows up.
	const levels = emerald.missing.map((x) => x.level);
	expect(levels.filter((l) => l === "Normal")).toHaveLength(
		ready(emerald.logic),
	);
	for (const l of ["None", "Partial", "Inspect", "SequenceBreak", "Cleared"])
		expect(levels).toContain(l);
	expect(levels).toContain(null);
	const names = emerald.missing.map((x) => x.name);
	expect(names).toEqual([...names].sort());

	const zelda = SlotDetail.parse(
		await mock.handle("get_slot", { name: "Gravi_Zelda" }),
	);
	expect(zelda.pack).toBeNull();
	expect(zelda.logic).toEqual({ kind: "NoPack", detail: { errors: 0 } });
	expect(zelda.items.length).toBeGreaterThan(0);
	expect(zelda.missing.every((x) => x.level === null)).toBe(true);

	expect(await mock.handle("get_slot", { name: "Ash" })).toBeNull();
	await mock.handle("disconnect_room", {});
	expect(await mock.handle("get_slot", { name: "Gravi_Emerald" })).toBeNull();
});

test("mockLogic=Loading|Failed sets the first slot's logic", async () => {
	for (const kind of ["Loading", "Failed"]) {
		const mock = createMock(
			new URLSearchParams(`mockRooms=1&mockActive=1&mockLogic=${kind}`),
		);
		const o = Overview.parse(await mock.handle("get_overview", {}));
		expect(o.slots[0].logic?.kind).toBe(kind);
		expect(o.slots[1].logic).toEqual({ kind: "NoPack", detail: { errors: 0 } });
		const d = SlotDetail.parse(
			await mock.handle("get_slot", { name: "Gravi_Emerald" }),
		);
		expect(d.logic.kind).toBe(kind);
		expect(d.pack?.uid).toBe("ap_emerald");
		if (d.logic.kind === "Failed") expect(d.errors).toContain(d.logic.detail);
	}
});

test("mock set_slot_pack saves the choice and restarts the room", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const packs = PackInfo.array().parse(await mock.handle("list_packs", {}));
	expect(packs.length).toBeGreaterThan(1);
	const runner = Overview.parse(await mock.handle("get_overview", {})).runner;
	const slot = async (name: string) =>
		SlotDetail.parse(await mock.handle("get_slot", { name }));

	await mock.handle("set_slot_pack", {
		name: "Gravi_Emerald",
		choice: { kind: "None" },
	});
	const none = await slot("Gravi_Emerald");
	expect(none.choice).toEqual({ kind: "None" });
	expect(none.logic).toEqual({ kind: "NoPack", detail: { errors: 0 } });
	expect(none.pack).toBeNull();
	expect(Overview.parse(mock.tick()).runner).toBe(runner + 1);
	expect(ChatEntry.array().parse(await mock.handle("get_chat", {}))).toEqual([
		expect.objectContaining({ id: 0 }),
	]);

	const emerald = packs.find((p) => p.uid === "ap_emerald");
	const variant = emerald?.variants[1].uid;
	await mock.handle("set_slot_pack", {
		name: "Gravi_Zelda",
		choice: { kind: "Pack", detail: { uid: "ap_emerald", variant } },
	});
	const zelda = await slot("Gravi_Zelda");
	expect(zelda.pack).toMatchObject({ uid: "ap_emerald", variant });
	expect(zelda.logic.kind).toBe("Ready");

	await mock.handle("set_slot_pack", {
		name: "Gravi_Emerald",
		choice: { kind: "Auto" },
	});
	expect((await slot("Gravi_Emerald")).pack?.uid).toBe("ap_emerald");
	expect(Overview.parse(mock.tick()).runner).toBe(runner + 3);

	expect(
		await mock
			.handle("set_slot_pack", { name: "Ash", choice: { kind: "Auto" } })
			.catch((e) => e),
	).toBeTypeOf("string");
});

test("mock set_slot_muted and set_slot_goal check like Rust and survive a reload", async () => {
	const state = seedMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const mock = createMock(new URLSearchParams(), state);
	const slot = async (name: string, m = mock) => {
		const d = SlotDetail.parse(await m.handle("get_slot", { name }));
		return { muted: d.muted, goal: d.goal };
	};
	const mute = (name: string, muted: boolean) =>
		mock.handle("set_slot_muted", { name, muted }).catch((e) => e);
	const pick = (name: string, location: string | null) =>
		mock.handle("set_slot_goal", { name, location }).catch((e) => e);
	const runner = Overview.parse(await mock.handle("get_overview", {})).runner;

	const known = {
		location: "Ever Grande City - Champion Wallace",
		picked: false,
		level: "None",
	};
	expect(await slot("Gravi_Emerald")).toEqual({ muted: false, goal: known });
	expect(await slot("Gravi_Zelda")).toEqual({ muted: false, goal: null });

	expect(await mute("Gravi_Emerald", true)).toBeNull();
	expect(await pick("Gravi_Emerald", "Granite Cave - Item 1")).toBeNull();
	// No level: the slot has no pack.
	expect(await pick("Gravi_Zelda", "Sanctuary")).toBeNull();
	const emerald = {
		muted: true,
		goal: { location: "Granite Cave - Item 1", picked: true, level: "Normal" },
	};
	const zelda = {
		muted: false,
		goal: { location: "Sanctuary", picked: true, level: null },
	};
	// No restart.
	expect(Overview.parse(mock.tick()).runner).toBe(runner);

	expect(await mute("Ash", true)).toBe("unknown slot Ash");
	expect(await pick("Ash", null)).toBe("unknown slot Ash");
	for (const location of ["Sanctuary", "granite cave - item 1", "Surf", ""])
		expect(await pick("Gravi_Emerald", location)).toBe(
			`unknown location ${location}`,
		);
	expect(await slot("Gravi_Emerald")).toEqual(emerald);
	expect(await slot("Gravi_Zelda")).toEqual(zelda);

	const reloaded = createMock(
		new URLSearchParams(),
		JSON.parse(JSON.stringify(state)),
	);
	expect(await slot("Gravi_Emerald", reloaded)).toEqual(emerald);
	expect(await slot("Gravi_Zelda", reloaded)).toEqual(zelda);

	expect(await pick("Gravi_Emerald", null)).toBeNull();
	expect(await slot("Gravi_Emerald")).toEqual({ muted: true, goal: known });
	await mock.handle("disconnect_room", {});
	expect(await mute("Gravi_Emerald", false)).toBe("no active room");
	expect(await pick("Gravi_Emerald", null)).toBe("no active room");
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

test("mock send_chat echoes, answers commands and validates like Rust", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const before = ChatEntry.array().parse(await mock.handle("get_chat", {}));
	expect(await mock.handle("send_chat", { text: "  !hint Surf " })).toBeNull();
	const added = ChatEntry.array()
		.parse(await mock.handle("get_chat", {}))
		.slice(before.length);
	expect(added.map((e) => [e.line.kind, e.line.parts[0].text])).toEqual([
		["Chat", "Gravi_Emerald: !hint Surf"],
		["CommandResult", "Mock reply to !hint Surf"],
	]);
	for (const bad of ["", "   ", "a\nb", "x".repeat(2001)]) {
		expect(await mock.handle("send_chat", { text: bad }).catch((e) => e)).toBe(
			"Invalid",
		);
	}
	expect(await mock.handle("send_chat", { text: "x".repeat(2000) })).toBeNull();

	const down = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockChatDown=1"),
	);
	expect(await down.handle("send_chat", { text: "hi" }).catch((e) => e)).toBe(
		"NotConnected",
	);
	const o = Overview.parse(await down.handle("get_overview", {}));
	expect(o.slots.find((r) => r.name === o.chat_slot)?.state.kind).toBe(
		"Reconnecting",
	);
	const none = createMock(new URLSearchParams("mockRooms=1"));
	expect(await none.handle("get_chat", {})).toEqual([]);
	expect(await none.handle("send_chat", { text: "hi" }).catch((e) => e)).toBe(
		"NotConnected",
	);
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
	expect((await getChat()).length).toBeGreaterThan(0); // the saved room is active
	// It was saved with no slots, so it has no chat slot.
	expect(await sendChat("hi")).toEqual({ ok: false, error: "NotConnected" });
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
	expect(calls[8][1]).toEqual({ text: "hi" });
	expect(calls[9][1]).toEqual({ url: "https://h/room/x" });
});

test("slot and pack wrappers call get_slot, list_packs and set_slot_pack", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	expect((await getSlot("Gravi_Emerald"))?.logic.kind).toBe("Ready");
	expect(await getSlot("Ash")).toBeNull();
	expect((await listPacks()).map((p) => p.uid)).toContain("ap_emerald");
	await setSlotPack("Gravi_Emerald", { kind: "None" });
	expect(calls).toEqual([
		["get_slot", { name: "Gravi_Emerald" }],
		["get_slot", { name: "Ash" }],
		["list_packs", {}],
		["set_slot_pack", { name: "Gravi_Emerald", choice: { kind: "None" } }],
	]);
});

test("setSlotMuted and setSlotGoal send their arguments and reject when the command fails", async () => {
	const calls: [string, unknown][] = [];
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		return mock.handle(cmd, args);
	});
	const name = "Gravi_Emerald";
	await setSlotMuted(name, true);
	await setSlotGoal(name, "Route 104 - Item 1");
	await setSlotGoal(name, null);
	expect(calls).toEqual([
		["set_slot_muted", { name, muted: true }],
		["set_slot_goal", { name, location: "Route 104 - Item 1" }],
		["set_slot_goal", { name, location: null }],
	]);

	const failing = createMock(
		new URLSearchParams("mockRooms=1&mockActive=1&mockSetPrefsError=1"),
	);
	mockIPC((cmd, args) => failing.handle(cmd, args));
	const before = await getSlot(name);
	await expect(setSlotMuted(name, true)).rejects.toBe(
		"mock: set_slot_muted failed",
	);
	await expect(setSlotGoal(name, "Route 104 - Item 1")).rejects.toBe(
		"mock: set_slot_goal failed",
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
	expect(await sendChat("hello")).toEqual({ ok: true, value: null });
	const chat = await getChat();
	expect(chat[chat.length - 1].line.parts[0].text).toBe("Gravi_Emerald: hello");
});

test("sendChat errors come back as typed results", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args));
	expect(await getChat()).toEqual([]); // no active room
	expect(await sendChat("hi")).toEqual({ ok: false, error: "NotConnected" });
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
	mockIPC((cmd, args) => mock.handle(cmd, args));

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
		value: { keyring_unavailable: false },
	});
	expect(
		await updateRoom("room-1", input({ password: { kind: "Clear" } })),
	).toEqual({ ok: true, value: { keyring_unavailable: true } });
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

// The JSON of room.rs `pack_ipc_shapes_match_the_contract`.
const packUi = {
	rev: 1,
	root: "tracker_default",
	settings: null,
	layouts: { tracker_default: { type: "array" } },
	smooth: { items: true, maps: false },
	disabled_filter: "greyscale, dim",
	maps: {
		world: {
			img: "images/w.png",
			location_size: 16,
			location_border_thickness: 2,
			location_shape: "diamond",
		},
	},
	pins: {
		world: [
			{ location: "Map/Hut", x: 1, y: 2, size: 16, border: 2, shape: null },
		],
	},
	locations: {
		"Map/Hut": {
			name: "Hut",
			sections: [
				{
					name: "Bed",
					count: 1,
					hosted: ["sword"],
					img: null,
					opened_img: "images/o.png",
					overlay_bg: null,
					real: 3,
				},
			],
		},
	},
};
const packState = {
	rev: 2,
	ui_rev: 1,
	items: {
		sword: {
			name: "Sword",
			icon: "images/s.png:@disabled",
			overlay: "2",
			overlay_color: "#dcdcdc",
			overlay_bg: "",
			overlay_align: "right",
			overlay_font_size: 0,
			overridden: true,
		},
	},
	sections: [[1, 2, true, 0, 2]],
	pins: { world: [[3, 1]] },
	overrides: 1,
	hints: [{ seq: 4, name: "ActivateTab", value: "Cave" }],
};

test("PackUi and PackState parse Rust's samples and reject malformed ones", () => {
	expect(PackUi.parse(packUi)).toEqual(packUi);
	expect(PackState.parse(packState)).toEqual(packState);
	const bad = (schema: typeof PackUi | typeof PackState, v: unknown) =>
		expect(schema.safeParse(v).success).toBe(false);
	const loc = packUi.locations["Map/Hut"];
	bad(PackUi, { ...packUi, smooth: undefined });
	bad(PackUi, { ...packUi, disabled_filter: null });
	bad(PackUi, {
		...packUi,
		maps: { world: { ...packUi.maps.world, location_shape: "circle" } },
	});
	bad(PackUi, {
		...packUi,
		locations: {
			"Map/Hut": { ...loc, sections: [{ ...loc.sections[0], real: "3" }] },
		},
	});
	bad(PackState, { ...packState, sections: [[1, 2, true, 0]] });
	bad(PackState, { ...packState, pins: { world: [[3, 1.5]] } });
	bad(PackState, {
		...packState,
		items: { sword: { ...packState.items.sword, overlay_align: "top" } },
	});
	bad(PackState, { ...packState, hints: [{ seq: 1, name: "reset" }] });
	bad(PackState, { ...packState, hints: undefined });
});

test("pack wrappers send the contract's commands and parse the replies", async () => {
	const calls: [string, unknown][] = [];
	mockIPC((cmd, args) => {
		calls.push([cmd, args]);
		if (cmd === "get_pack_ui") return packUi;
		if (cmd === "get_pack_state")
			return args && "since" in args && args.since === 2 ? null : packState;
		return null;
	});
	expect(await getPackUi("P1")).toEqual(packUi);
	expect(await getPackState("P1", null)).toEqual(packState);
	expect(await getPackState("P1", 2)).toBeNull();
	await clickItem("P1", "sword", "Middle");
	await clickSection("P1", "Map/Hut", 0, "Right");
	await resetOverrides("P1");
	expect(calls).toEqual([
		["get_pack_ui", { name: "P1" }],
		["get_pack_state", { name: "P1", since: null }],
		["get_pack_state", { name: "P1", since: 2 }],
		["click_item", { name: "P1", code: "sword", button: "Middle" }],
		[
			"click_section",
			{ name: "P1", location: "Map/Hut", section: 0, button: "Right" },
		],
		["reset_overrides", { name: "P1" }],
	]);
	mockIPC(() => {
		throw "no pack";
	});
	await expect(getPackUi("P1")).rejects.toBe("no pack");
});

test("packImageUrl goes through convertFileSrc with the pack scheme", () => {
	mockConvertFileSrc("linux");
	expect(packImageUrl(3, "P1", "images/a.png")).toBe(
		"pack://localhost/3%2FP1%2Fimages%2Fa.png",
	);
	// The slot is encoded twice, so its "/" can't split the path (decoded twice in Rust).
	expect(packImageUrl(3, "Al/ice é", "/images/a b.png")).toBe(
		"pack://localhost/3%2FAl%252Fice%2520%25C3%25A9%2F%2Fimages%2Fa%20b.png",
	);
	mockConvertFileSrc("windows");
	expect(packImageUrl(3, "a/b", "x.png")).toBe(
		"http://pack.localhost/3%2Fa%252Fb%2Fx.png",
	);
	expect(mockPackImage("3/P1//images/maps/overworld.png")).toMatch(
		/^data:image\/svg\+xml,/,
	);
});

test("mock pack: valid UI and state, since, clicks, overrides, reset and hints", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	const name = { name: "Gravi_Emerald" };
	const ui = PackUi.parse(await mock.handle("get_pack_ui", name));
	const state = async (since: number | null = null) =>
		PackState.nullable().parse(
			await mock.handle("get_pack_state", { ...name, since }),
		);
	const s0 = await state();
	expect(s0?.ui_rev).toBe(ui.rev);
	expect(Object.keys(ui.pins).map((m) => s0?.pins[m].length)).toEqual(
		Object.values(ui.pins).map((p) => p.length),
	);
	expect(await state(s0?.rev)).toBeNull();

	await mock.handle("click_item", { ...name, code: "lamp", button: "Left" });
	const s1 = await state(s0?.rev);
	expect(s1?.items.lamp).toMatchObject({
		icon: "images/items/lamp.png",
		overridden: true,
	});
	expect(s1?.overrides).toBe(1);
	// The lantern puts the cave chest in logic: its pin turns from None (2) to Normal (1).
	expect([s0?.pins.cave[0][0], s1?.pins.cave[0][0]]).toEqual([2, 1]);

	// The Tower's ref section clears the Depths chest it points at.
	const ref = ui.locations["Overworld/Tower"].sections[0].real;
	expect(ref).toBe(ui.locations["Cave/Depths"].sections[0].real);
	await mock.handle("click_section", {
		...name,
		location: "Overworld/Tower",
		section: 0,
		button: "Left",
	});
	const s2 = await state();
	expect(s2?.sections[ref][0]).toBe(1);
	expect(s2?.overrides).toBe(2);

	mock.hint("ActivateTab", "Cave");
	const s3 = await state(s2?.rev);
	expect(s3?.hints).toEqual([{ seq: 1, name: "ActivateTab", value: "Cave" }]);

	await mock.handle("reset_overrides", name);
	const s4 = await state(s3?.rev);
	expect(s4?.overrides).toBe(0);
	expect(s4?.sections).toEqual(s0?.sections);
	expect(s4?.hints).toHaveLength(1);
});

test("mock pack commands fail like Rust", async () => {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	await expect(mock.handle("get_pack_ui", { name: "Ash" })).rejects.toBe(
		"not one of your slots",
	);
	await expect(
		mock.handle("get_pack_ui", { name: "Gravi_Zelda" }),
	).rejects.toBe("no pack");
	await mock.handle("disconnect_room", {});
	await expect(
		mock.handle("get_pack_state", { name: "Gravi_Emerald", since: null }),
	).rejects.toBe("no active room");
});

test("logic setup schemas accept the Rust serde shapes, and nothing else", () => {
	const setup = {
		path: "/home/p/Archipelago.AppImage",
		version: null,
		chosen: false,
		worlds: "/home/p/.local/share/Archipelago/worlds",
		helper: "Missing",
		tracker: false,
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
