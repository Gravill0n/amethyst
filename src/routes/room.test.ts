import { expect, test } from "vitest";
import { goalLabel, itemsText, relativeTime, stateText } from "./room.tsx";

test("goal status codes map to labels", () => {
	expect([0, 5, 10, 20, 30, null, 99].map(goalLabel)).toEqual([
		"Unknown",
		"Connected",
		"Ready",
		"Playing",
		"Goal",
		"Unknown",
		"Unknown",
	]);
});

test("state badge text", () => {
	const now = 1_000_000;
	expect(stateText({ kind: "Connected" }, now)).toBe("Connected");
	expect(stateText({ kind: "Connecting" }, now)).toBe("Connecting");
	expect(
		stateText(
			{ kind: "Reconnecting", detail: { attempt: 1, retry_at: now + 4_200 } },
			now,
		),
	).toBe("Reconnecting in 5s");
	// A retry time already past never shows a negative countdown.
	expect(
		stateText(
			{ kind: "Reconnecting", detail: { attempt: 1, retry_at: now - 9_000 } },
			now,
		),
	).toBe("Reconnecting in 0s");
	expect(
		stateText({ kind: "Refused", detail: ["InvalidSlot", "InvalidGame"] }, now),
	).toBe("Refused: InvalidSlot, InvalidGame");
});

test("relative time picks the largest whole unit", () => {
	const now = 10 * 86_400_000;
	expect(relativeTime(null, now, "en")).toBe("—");
	expect(relativeTime(now, now, "en")).toBe("now");
	expect(relativeTime(now - 30_000, now, "en")).toBe("30 seconds ago");
	expect(relativeTime(now - 5 * 60_000, now, "en")).toBe("5 minutes ago");
	expect(relativeTime(now - 3 * 3_600_000, now, "en")).toBe("3 hours ago");
	expect(relativeTime(now - 2 * 86_400_000, now, "en")).toBe("2 days ago");
	expect(relativeTime(now - 5 * 60_000, now, "fr")).toBe("il y a 5 minutes");
});

test("items cell: count and latest item for yours, dash for others", () => {
	const item = { name: "Surf", sender: "Bob" };
	expect(itemsText({ items_received: 42, last_item: item })).toBe(
		"42 · Surf from Bob",
	);
	expect(itemsText({ items_received: 0, last_item: null })).toBe("0");
	expect(itemsText({ items_received: null, last_item: null })).toBe("—");
});
