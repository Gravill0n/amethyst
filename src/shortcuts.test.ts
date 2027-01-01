import { expect, test } from "vitest";
import { matches, SHORTCUTS, type ShortcutId } from "./shortcuts.ts";

/** The shortcuts that a key press triggers. */
function hit(e: Partial<KeyboardEvent>): ShortcutId[] {
	const event = {
		key: "",
		code: "",
		altKey: false,
		ctrlKey: false,
		metaKey: false,
		shiftKey: false,
		isComposing: false,
		...e,
	} as KeyboardEvent;
	return (Object.keys(SHORTCUTS) as ShortcutId[]).filter((id) =>
		matches(id, event),
	);
}

test("each key triggers its own shortcut only", () => {
	const alt = { altKey: true };
	expect(hit({ ...alt, key: "ArrowLeft", code: "ArrowLeft" })).toEqual([
		"back",
	]);
	expect(hit({ ...alt, key: "ArrowRight", code: "ArrowRight" })).toEqual([
		"forward",
	]);
	expect(hit({ ...alt, key: "0", code: "Digit0" })).toEqual(["overview"]);
	expect(hit({ ...alt, key: "1", code: "Digit1" })).toEqual(["game1"]);
	expect(hit({ ...alt, key: "8", code: "Digit8" })).toEqual(["game8"]);
	expect(hit({ ...alt, key: "9", code: "Digit9" })).toEqual([]);
	expect(hit({ ...alt, key: "h", code: "KeyH" })).toEqual(["hints"]);
	expect(hit({ ...alt, key: "n", code: "KeyN" })).toEqual(["notes"]);
	expect(hit({ ...alt, key: "c", code: "KeyC" })).toEqual(["chat"]);
	expect(hit({ ...alt, key: "r", code: "KeyR" })).toEqual(["request"]);
	expect(hit({ ctrlKey: true, key: ",", code: "Comma" })).toEqual(["settings"]);
	expect(hit({ ctrlKey: true, key: "k", code: "KeyK" })).toEqual(["jump"]);
	expect(hit({ key: "k", code: "KeyK" })).toEqual([]);
});

test("AZERTY: digits by their place, letters and the comma by what they type", () => {
	const alt = { altKey: true };
	expect(hit({ ...alt, key: "à", code: "Digit0" })).toEqual(["overview"]);
	expect(hit({ ...alt, key: "&", code: "Digit1" })).toEqual(["game1"]);
	expect(hit({ ...alt, key: "_", code: "Digit8" })).toEqual(["game8"]);
	expect(hit({ ctrlKey: true, key: ",", code: "KeyM" })).toEqual(["settings"]);
	// The key where QWERTY has its comma types a semicolon.
	expect(hit({ ctrlKey: true, key: ";", code: "Comma" })).toEqual([]);
});

test("? with or without Shift, and Esc", () => {
	expect(hit({ key: "?", code: "Slash", shiftKey: true })).toEqual(["list"]);
	expect(hit({ key: "?", code: "KeyM", shiftKey: true })).toEqual(["list"]);
	expect(hit({ key: "?", code: "KeyW" })).toEqual(["list"]);
	expect(hit({ key: "Escape", code: "Escape" })).toEqual(["leave"]);
	expect(hit({ key: "?", altKey: true })).toEqual([]);
	expect(hit({ key: "?", ctrlKey: true, altKey: true })).toEqual([]);
	expect(hit({ key: "?", isComposing: true })).toEqual([]);
	expect(hit({ key: "Escape", isComposing: true })).toEqual([]);
});

test("/ with or without Shift, as AZERTY types it", () => {
	expect(hit({ key: "/", code: "Slash" })).toEqual(["filter"]);
	expect(hit({ key: "/", code: "Period", shiftKey: true })).toEqual(["filter"]);
	expect(hit({ key: "/", ctrlKey: true })).toEqual([]);
});

test("Caps Lock changes nothing", () => {
	expect(hit({ altKey: true, key: "H", code: "KeyH" })).toEqual(["hints"]);
});

test("AltGr, other modifiers and plain typing trigger nothing", () => {
	const at = { key: "@", code: "Digit0" };
	// Windows sends Ctrl and Alt for AltGr, Linux neither.
	expect(hit({ ...at, ctrlKey: true, altKey: true })).toEqual([]);
	expect(hit(at)).toEqual([]);
	const one = { key: "1", code: "Digit1" };
	expect(hit({ ...one, ctrlKey: true })).toEqual([]);
	expect(hit({ ...one, altKey: true, shiftKey: true })).toEqual([]);
	expect(hit({ ...one, altKey: true, metaKey: true })).toEqual([]);
	expect(hit({ key: "h", code: "KeyH" })).toEqual([]);
	expect(hit({ key: ",", code: "Comma" })).toEqual([]);
	expect(hit({ key: "ArrowLeft", code: "ArrowLeft" })).toEqual([]);
});

test("a key pressed while an input method composes triggers nothing", () => {
	expect(
		hit({ altKey: true, key: "h", code: "KeyH", isComposing: true }),
	).toEqual([]);
});
