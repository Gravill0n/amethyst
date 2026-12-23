import { expect, test } from "vitest";
import type { HintRow } from "../ipc.ts";
import { hintMarks, hintStatusLabel } from "./hints.tsx";

const hint = (receiving: string, finding: string, rest = {}): HintRow => ({
	receiving,
	finding,
	item: "Surf",
	location: "Route 110 - Item 1",
	entrance: "",
	found: false,
	status: 0,
	item_flags: 1,
	...rest,
});

test("marks your slots as receiver (for you) or finder (against you)", () => {
	const mine = new Set(["A", "B"]);
	expect(hintMarks(hint("A", "X"), mine)).toEqual({
		forYou: true,
		againstYou: false,
	});
	expect(hintMarks(hint("X", "B"), mine)).toEqual({
		forYou: false,
		againstYou: true,
	});
	// A hint between two of your slots is both.
	expect(hintMarks(hint("A", "B"), mine)).toEqual({
		forYou: true,
		againstYou: true,
	});
});

test("status label: Found, else Not found and the hint status", () => {
	expect(
		[0, 10, 20, 30, 40, 99].map((status) =>
			hintStatusLabel(hint("A", "X", { status })),
		),
	).toEqual([
		"Not found · Unspecified",
		"Not found · No priority",
		"Not found · Avoid",
		"Not found · Priority",
		"Found",
		"Not found · Unspecified",
	]);
	expect(hintStatusLabel(hint("A", "X", { found: true, status: 0 }))).toBe(
		"Found",
	);
});
