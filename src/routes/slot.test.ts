import { expect, test } from "vitest";
import {
	choiceOf,
	levelBadge,
	packsFor,
	validateSlotSearch,
	viewOf,
} from "./slot.tsx";

test("missing location levels map to badges", () => {
	expect(
		(
			[
				"Normal",
				"SequenceBreak",
				"Inspect",
				"Partial",
				"None",
				"Cleared",
				null,
			] as const
		).map((l) => levelBadge(l)?.text ?? null),
	).toEqual([
		"In logic",
		"Sequence break",
		"Inspect",
		"Out of logic",
		"Out of logic",
		null,
		null,
	]);
});

test("packs for the slot's game come first and the first one is automatic", () => {
	const pack = (uid: string, game_name: string) => ({
		uid,
		name: uid,
		game_name,
		version: "1",
		variants: [],
	});
	const packs = [
		pack("a", "Celeste"),
		pack("b", "Pokémon Emerald"),
		pack("c", "pokemon emerald"),
	];
	const { auto, sorted } = packsFor(packs, "Pokemon Emerald");
	expect(auto?.uid).toBe("b");
	expect(sorted.map((p) => p.uid)).toEqual(["b", "c", "a"]);
	expect(packsFor(packs, "Zelda").auto).toBeNull();
});

test("select values map to pack choices", () => {
	expect(choiceOf("auto", "x")).toEqual({ kind: "Auto" });
	expect(choiceOf("none", "")).toEqual({ kind: "None" });
	expect(choiceOf("ap_emerald", "v")).toEqual({
		kind: "Pack",
		detail: { uid: "ap_emerald", variant: "v" },
	});
});

test("the slot view comes from the URL, else Tracker with a pack and Details without", () => {
	expect(validateSlotSearch({ view: "details" })).toEqual({ view: "details" });
	expect(validateSlotSearch({ view: "tracker" })).toEqual({ view: "tracker" });
	expect(validateSlotSearch({ view: "map" })).toEqual({});
	expect(validateSlotSearch({})).toEqual({});
	expect(viewOf(undefined, true)).toBe("tracker");
	expect(viewOf(undefined, false)).toBe("details");
	expect(viewOf("details", true)).toBe("details");
	expect(viewOf("tracker", false)).toBe("tracker");
});
