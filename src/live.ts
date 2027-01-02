import { useSyncExternalStore } from "react";
import {
	activateRoom,
	disconnectRoom,
	getOverview,
	type Overview,
	onOverview,
	reopenRoom,
} from "./ipc.ts";

/** The connected room as last heard of, the only copy in the app; null without one. */
let current: Overview | null = null;
/** The last event, whatever its room. */
let event: Overview | null = null;
const listeners = new Set<() => void>();

// Answers can come in another order than their calls: one older than what is shown is dropped.
let calls = 0;
let shown = 0;

function show(o: Overview | null) {
	current = o;
	for (const l of listeners) l();
}

/** Whether event `e` is about the same room as `o`, and not from before its last restart. */
const follows = (e: Overview | null, o: Overview | null): e is Overview =>
	!!e && e.room_id === o?.room_id && e.runner >= o.runner;

export const currentOverview = () => current;

/** The connected room, live. With `id`, null unless it is that room. */
export function useOverview(id?: string): Overview | null {
	const o = useSyncExternalStore(subscribe, currentOverview);
	return id === undefined || o?.room_id === id ? o : null;
}

/** Calls `l` at each change of the connected room; gives what stops it. */
export function subscribe(l: () => void) {
	listeners.add(l);
	return () => {
		listeners.delete(l);
	};
}

/** Follows the connected room for as long as the app runs: call it once, at start. */
export async function followOverview(): Promise<void> {
	await onOverview((o) => {
		event = o;
		if (follows(o, current)) show(o);
	});
	await loadOverview();
}

/** Reads the connected room again; connects nothing. For route loaders, and after a command that can
 * change which room is connected. */
export async function loadOverview(): Promise<Overview | null> {
	const call = ++calls;
	const before = event;
	const o = await getOverview();
	if (call > shown) {
		shown = call;
		// An event that came since the call is at least as new as the answer.
		show(event !== before && follows(event, o) ? event : o);
	}
	return current;
}

/** Connects room `id` in place of the current one, and shows it. Rejects if that fails. */
export async function connect(id: string): Promise<void> {
	await activateRoom(id);
	await loadOverview();
}

/** Opens room `id`, which closed, and connects it. Rejects if that fails. */
export async function reopen(id: string): Promise<void> {
	await reopenRoom(id);
	await loadOverview();
}

/** Leaves the room, also for the next launch. Rejects, and changes nothing, if that fails. */
export async function disconnect(): Promise<void> {
	await disconnectRoom();
	shown = ++calls;
	show(null);
}
