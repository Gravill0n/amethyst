import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import type { ChatEntry } from "../ipc.ts";
import { createMock } from "../mock/ipc.ts";
import {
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
});

test("merge dedupes by id, keeps id order, caps at the newest 500", () => {
	const merged = mergeChat([entry(1), entry(2)], [entry(2, "again"), entry(0)]);
	expect(merged.map((e) => e.id)).toEqual([0, 1, 2]);
	expect(merged[2].line.parts[0].text).toBe("again");
	const many = mergeChat(
		[],
		Array.from({ length: 600 }, (_, i) => entry(i)),
	);
	expect(many).toHaveLength(500);
	expect(many[0].id).toBe(100);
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
	expect(c({ kind: "player", text: "a", mine: true })).toContain(
		"text-fuchsia-700",
	);
	expect(c({ kind: "player", text: "a" })).toContain("text-amber-700");
	expect(c({ kind: "item", text: "a", flags: 1 })).toContain("text-violet-700");
	expect(c({ kind: "item", text: "a", flags: 2 })).toContain("text-blue-700");
	expect(c({ kind: "item", text: "a", flags: 4 })).toContain("text-red-600");
	expect(c({ kind: "item", text: "a" })).toContain("text-cyan-700");
	expect(c({ kind: "location", text: "a" })).toContain("text-emerald-700");
	expect(c({ kind: "entrance", text: "a" })).toContain("text-sky-700");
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
