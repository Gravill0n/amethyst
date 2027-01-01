import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import type { ChatEntry } from "../ipc.ts";
import { createMock } from "../mock/ipc.ts";
import {
	chatLines,
	checkSay,
	followChat,
	itemKind,
	mergeChat,
	partClass,
} from "./chat-panel.tsx";

// mockIPC writes to `window`; Vitest runs in Node, so alias it to globalThis.
beforeAll(() => {
	vi.stubGlobal("window", globalThis);
});
afterEach(() => clearMocks());

const entry = (id: number, text = `line ${id}`): ChatEntry => ({
	id,
	time: id,
	line: { kind: "Chat", parts: [{ kind: "text", text }] },
	slots: [],
});

test("merge dedupes by id, keeps id order, caps at the newest 2,000", () => {
	const merged = mergeChat([entry(1), entry(2)], [entry(2, "again"), entry(0)]);
	expect(merged.map((e) => e.id)).toEqual([0, 1, 2]);
	expect(merged[2].line.parts[0].text).toBe("again");
	const many = mergeChat(
		[],
		Array.from({ length: 2100 }, (_, i) => entry(i)),
	);
	expect(many).toHaveLength(2000);
	expect(many[0].id).toBe(100);
});

test("a game's chat has its own lines and the players' messages, the newest 500", () => {
	const line = (id: number, kind: string, slots: string[] = []) => ({
		...entry(id),
		line: { kind, parts: [] },
		slots,
	});
	const room = [
		line(0, "Join"),
		line(1, "ItemSend", ["A", "B"]),
		line(2, "ItemSend", ["B"]),
		line(3, "Chat"),
		line(4, "CommandResult", ["B"]),
		line(5, "ServerChat"),
		line(6, "ItemSend"),
	];
	expect(chatLines(room, "A").map((e) => e.id)).toEqual([1, 3, 5]);
	expect(chatLines(room, null)).toEqual(room);

	// Counted after the filter: the others' 1,500 items don't push A's line out.
	const release = Array.from({ length: 1500 }, (_, i) =>
		line(10 + i, "ItemSend", ["B"]),
	);
	expect(chatLines([...room, ...release], "A")).toHaveLength(3);
	expect(chatLines([...room, ...release], "B").map((e) => e.id)).toEqual(
		release.slice(-500).map((e) => e.id),
	);
});

test("item flags: progression > useful > trap > filler", () => {
	expect([1, 2, 4, 0, undefined, 3, 6, 7].map(itemKind)).toEqual([
		"progression",
		"useful",
		"trap",
		"filler",
		"filler",
		"progression",
		"useful",
		"progression",
	]);
});

test("part colours", () => {
	const c = (p: Parameters<typeof partClass>[0]) => partClass(p);
	expect(c({ kind: "player", text: "a", mine: true })).toContain("text-mine");
	expect(c({ kind: "player", text: "a" })).toContain("text-other");
	expect(c({ kind: "item", text: "a", flags: 1 })).toContain(
		"text-progression",
	);
	expect(c({ kind: "item", text: "a", flags: 2 })).toContain("text-useful");
	expect(c({ kind: "item", text: "a", flags: 4 })).toContain("text-danger");
	expect(c({ kind: "item", text: "a" })).toContain("text-filler");
	expect(c({ kind: "location", text: "a" })).toContain("text-location");
	expect(c({ kind: "entrance", text: "a" })).toContain("text-location");
	expect(c({ kind: "text", text: "a" })).toBe("");
});

test("say check mirrors Rust: trimmed, non-empty, no control chars, ≤ 2000 chars", () => {
	expect(checkSay("   ")).toBeNull();
	expect(checkSay("  !hint Surf ")).toEqual({ ok: true, text: "!hint Surf" });
	const invalid = { ok: false, error: "Invalid" };
	expect(checkSay("a\u0007b")).toEqual(invalid);
	expect(checkSay("a\tb")).toEqual(invalid);
	expect(checkSay("é".repeat(2000))).toMatchObject({ ok: true });
	expect(checkSay("é".repeat(2001))).toEqual(invalid);
	// Counted in chars, not UTF-16 units.
	expect(checkSay("😀".repeat(2000))).toMatchObject({ ok: true });
});

/** A mock backend whose commands are recorded; `followChat` feeding the returned `lines`. */
function follow(runner = 1) {
	const mock = createMock(new URLSearchParams("mockRooms=1&mockActive=1"));
	mockIPC((cmd, args) => mock.handle(cmd, args), { shouldMockEvents: true });
	// Record every invoke, the event plugin's included; a listen is recorded once it is
	// registered, a tick late, like a round trip to Rust.
	const cmds: string[] = [];
	const internals = (
		window as unknown as {
			__TAURI_INTERNALS__: {
				invoke: (cmd: string, ...a: unknown[]) => unknown;
			};
		}
	).__TAURI_INTERNALS__;
	const invoke = internals.invoke;
	internals.invoke = async (cmd, ...a) => {
		if (cmd === "plugin:event|listen")
			await new Promise((r) => setTimeout(r, 1));
		cmds.push(cmd);
		return invoke(cmd, ...a);
	};
	let lines: ChatEntry[] = [];
	const stop = followChat(runner, (add) => {
		lines = mergeChat(lines, add);
	});
	const settle = () => new Promise((r) => setTimeout(r, 5));
	return { mock, cmds, stop, settle, lines: () => lines };
}

test("followChat listens before loading, so no line is lost in between", async () => {
	const { mock, cmds, stop, settle, lines } = follow();
	await settle();
	expect(cmds.filter((c) => c !== "plugin:event|unlisten")).toEqual([
		"plugin:event|listen",
		"get_chat",
	]);
	const seeded = lines().length;
	await mock.emitTick();
	expect(lines()).toHaveLength(seeded + 1);
	stop();
	await mock.emitTick();
	expect(lines()).toHaveLength(seeded + 1);
});

test("followChat keeps a line changed while the older buffer loads", async () => {
	const { mock, stop, settle, lines } = follow();
	// The buffer as read by Rust, whose answer comes after the event.
	const loaded = await mock.handle("get_chat", {});
	let answer = (_: unknown) => {};
	const late = new Promise((r) => {
		answer = r;
	});
	vi.spyOn(mock, "handle").mockReturnValueOnce(late);
	await settle();
	const changed = { ...entry(3), slots: ["Gravi_Emerald", "Gravi_Zelda"] };
	await emit("chat", { runner: 1, lines: [changed] });
	answer(loaded);
	await settle();
	expect(lines()).toHaveLength(11);
	expect(lines()[3]).toEqual(changed);

	// Later changes still replace it.
	const again = { ...changed, slots: [] };
	await emit("chat", { runner: 1, lines: [again] });
	expect(lines()[3]).toEqual(again);
	stop();
});

test("followChat ignores another runner's lines; a restart starts ids over", async () => {
	const { mock, stop, settle, lines } = follow();
	await settle();
	mock.restart(); // runner 2, ids from 0: runner 1's follower must not merge them
	await mock.emitTick();
	expect(lines().map((e) => e.line.kind)).toEqual([
		"Join",
		"ItemSend",
		"ItemSend",
		"ItemSend",
		"Hint",
		"Chat",
		"ServerChat",
		"Countdown",
		"CommandResult",
		"Goal",
		"Part",
	]);
	stop();

	// What the panel does on the new runner: start empty and follow it.
	let fresh: ChatEntry[] = [];
	const stop2 = followChat(2, (add) => {
		fresh = mergeChat(fresh, add);
	});
	await settle();
	await mock.emitTick();
	expect(fresh.map((e) => e.line.parts.at(-2)?.text)).toEqual([
		"Check 1",
		"Check 2",
	]);
	stop2();
});

test("followChat stopped before listening resolves never adds or keeps a listener", async () => {
	const { mock, cmds, stop, settle, lines } = follow();
	stop();
	await settle();
	expect(cmds).toContain("plugin:event|unlisten");
	expect(cmds).not.toContain("get_chat");
	await mock.emitTick();
	expect(lines()).toEqual([]);
});
