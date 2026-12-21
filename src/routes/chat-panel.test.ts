import { expect, test } from "vitest";
import type { ChatEntry } from "../ipc.ts";
import { checkSay, itemKind, mergeChat, partClass } from "./chat-panel.tsx";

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
