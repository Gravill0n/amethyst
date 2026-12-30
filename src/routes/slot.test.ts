import { expect, test } from "vitest";
import { levelBadge } from "./slot.tsx";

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
