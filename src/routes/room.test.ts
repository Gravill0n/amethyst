import { expect, test } from "vitest";
import { goalLabel, relativeTime, trouble } from "./room.tsx";

test("goal status codes map to labels", () => {
	expect([0, 5, 10, 20, 30, null, 99].map(goalLabel)).toEqual([
		"Offline",
		"Connected",
		"Ready",
		"Playing",
		"Goal reached",
		"Unknown",
		"Unknown",
	]);
});

test("a connection is worth a word only when something is wrong with it", () => {
	const now = 1_000_000;
	expect(trouble({ kind: "Connected" }, now)).toBeNull();
	expect(
		trouble({ kind: "WebTracker", detail: { updated_at: now } }, now),
	).toBeNull();
	expect(trouble({ kind: "Connecting" }, now)).toBe("Connecting");
	const reconnecting = (retry_at: number) =>
		trouble({ kind: "Reconnecting", detail: { attempt: 1, retry_at } }, now);
	expect(reconnecting(now + 4_200)).toBe("Reconnecting in 5s");
	// A retry time already past never shows a negative countdown.
	expect(reconnecting(now - 9_000)).toBe("Reconnecting in 0s");
	expect(
		trouble({ kind: "Refused", detail: ["InvalidSlot", "InvalidGame"] }, now),
	).toBe("Refused: InvalidSlot, InvalidGame");
});

test("relative time picks the largest whole unit, from a minute up", () => {
	const now = 10 * 86_400_000;
	expect(relativeTime(now, now, "en")).toBe("now");
	expect(relativeTime(now - 59_000, now, "en")).toBe("now");
	expect(relativeTime(now - 5 * 60_000, now, "en")).toBe("5 min. ago");
	expect(relativeTime(now - 3 * 3_600_000, now, "en")).toBe("3 hr. ago");
	expect(relativeTime(now - 2 * 86_400_000, now, "en")).toBe("2 days ago");
	expect(relativeTime(now - 5 * 60_000, now, "fr")).toBe("il y a 5\u00a0min");
	expect(relativeTime(now, now, "fr")).toBe("maintenant");
});
