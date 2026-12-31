import { useEffect, useEffectEvent } from "react";

export type ShortcutId =
	| "back"
	| "forward"
	| "overview"
	| "hints"
	| "settings"
	| `game${number}`;

/** Every shortcut, as its key label shows it. The listener reads the same text, so the two can't
 * differ. Your games are in sidebar order; from the 9th on they have none. */
export const SHORTCUTS: { readonly [id in ShortcutId]?: string } = {
	back: "Alt ←",
	forward: "Alt →",
	overview: "Alt 0",
	game1: "Alt 1",
	game2: "Alt 2",
	game3: "Alt 3",
	game4: "Alt 4",
	game5: "Alt 5",
	game6: "Alt 6",
	game7: "Alt 7",
	game8: "Alt 8",
	hints: "Alt H",
	settings: "Ctrl ,",
};

const KEYS: Record<string, string> = { "←": "ArrowLeft", "→": "ArrowRight" };

/** Whether `e` is the shortcut `id`, with its modifier and no other: AltGr is Ctrl+Alt on Windows. */
export function matches(id: ShortcutId, e: KeyboardEvent): boolean {
	const [mod, key] = SHORTCUTS[id]?.split(" ") ?? [];
	if (
		!key ||
		e.isComposing ||
		e.altKey !== (mod === "Alt") ||
		e.ctrlKey !== (mod === "Ctrl") ||
		e.metaKey ||
		e.shiftKey
	)
		return false;
	// A digit by its place on the keyboard: AZERTY types "&" there.
	if (/\d/.test(key)) return e.code === `Digit${key}`;
	return e.key.toUpperCase() === (KEYS[key] ?? key).toUpperCase();
}

/** Runs `run` on the shortcut `id` while the component is mounted; nothing else handles that key.
 * A held key runs it once. */
export function useShortcut(id: ShortcutId, run: () => void) {
	const onKey = useEffectEvent((e: KeyboardEvent) => {
		if (!matches(id, e)) return;
		// Also when it repeats or has nowhere to go: the web view has its own Alt+Left.
		e.preventDefault();
		if (!e.repeat) run();
	});
	useEffect(() => {
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);
}
