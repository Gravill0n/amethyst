import { useEffect, useEffectEvent } from "react";
import { m } from "./paraglide/messages.js";

export type ShortcutId =
	| "back"
	| "forward"
	| "jump"
	| "overview"
	| "hints"
	| "settings"
	| "notes"
	| "chat"
	| "leave"
	| "request"
	| "filter"
	| "list"
	| `game${number}`;

interface Shortcut {
	/** As its key label shows it. The listener reads the same text, so the two can't differ. */
	keys: string;
	/** "move" goes somewhere: it closes an open dialog first. The others wait for it to close.
	 * "game" works on a game's page only. */
	group: "move" | "any" | "game";
	/** What it does, in the list of shortcuts. Your games share the line of the first one. */
	label?: () => string;
	/** What the list shows instead of `keys`. */
	listKeys?: () => string;
}

const game = (n: number): Shortcut => ({ keys: `Alt ${n}`, group: "move" });

/** Every shortcut, in the order of the list. Your games are in sidebar order; from the 9th on they
 * have none. */
export const SHORTCUTS: { readonly [id in ShortcutId]?: Shortcut } = {
	back: { keys: "Alt ←", group: "move", label: m.nav_back },
	forward: { keys: "Alt →", group: "move", label: m.nav_forward },
	jump: { keys: "Ctrl K", group: "move", label: m.jump_label },
	overview: { keys: "Alt 0", group: "move", label: m.sidebar_overview },
	game1: {
		...game(1),
		label: m.shortcuts_games,
		listKeys: m.shortcuts_games_keys,
	},
	game2: game(2),
	game3: game(3),
	game4: game(4),
	game5: game(5),
	game6: game(6),
	game7: game(7),
	game8: game(8),
	hints: { keys: "Alt H", group: "move", label: m.hints_heading },
	settings: { keys: "Ctrl ,", group: "move", label: m.settings_heading },
	notes: { keys: "Alt N", group: "move", label: m.settings_notify_heading },
	chat: { keys: "Alt C", group: "any", label: m.shortcuts_chat },
	leave: {
		keys: "Esc",
		group: "any",
		label: m.shortcuts_leave,
		listKeys: m.shortcuts_leave_keys,
	},
	list: { keys: "?", group: "any", label: m.shortcuts_list },
	request: {
		keys: "Alt R",
		group: "game",
		label: m.hints_request_heading,
	},
	filter: { keys: "/", group: "game", label: m.slot_filter_label },
};

const KEYS: Record<string, string> = {
	"←": "ArrowLeft",
	"→": "ArrowRight",
	Esc: "Escape",
};

/** Whether `e` is the shortcut `id`, with its modifier and no other: AltGr is Ctrl+Alt on Windows.
 * Shift counts only beside a modifier: "?" needs it on most keyboards. */
export function matches(id: ShortcutId, e: KeyboardEvent): boolean {
	const [key, mod] = SHORTCUTS[id]?.keys.split(" ").reverse() ?? [];
	if (
		!key ||
		e.isComposing ||
		e.altKey !== (mod === "Alt") ||
		e.ctrlKey !== (mod === "Ctrl") ||
		e.metaKey ||
		(mod && e.shiftKey)
	)
		return false;
	// A digit by its place on the keyboard: AZERTY types "&" there.
	if (/\d/.test(key)) return e.code === `Digit${key}`;
	return e.key.toUpperCase() === (KEYS[key] ?? key).toUpperCase();
}

/** What takes typed text: the fields, and a select, which looks for it in its options. */
const FIELD = "input:not([type=checkbox], [type=radio]), select, textarea";

/** Runs `run` on the shortcut `id` while the component is mounted; nothing else handles that key.
 * A held key runs it once. */
export function useShortcut(id: ShortcutId, run: () => void) {
	const onKey = useEffectEvent((e: KeyboardEvent) => {
		if (!matches(id, e)) return;
		const dialog = document.querySelector<HTMLDialogElement>("dialog[open]");
		if (dialog && SHORTCUTS[id]?.group !== "move") return;
		// A key without a modifier is typed in a field; Esc is only for leaving one.
		const plain = !e.altKey && !e.ctrlKey;
		if (plain && !!document.activeElement?.matches(FIELD) !== (id === "leave"))
			return;
		// Also when it repeats or has nowhere to go: the web view has its own Alt+Left, and its Esc
		// empties a search field.
		e.preventDefault();
		if (e.repeat) return;
		// While it is open nothing else can take the focus, the new page included.
		dialog?.close();
		run();
	});
	useEffect(() => {
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);
}
