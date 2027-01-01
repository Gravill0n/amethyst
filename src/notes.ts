import { useSyncExternalStore } from "react";
import { getNotes, onNote, type RoomNote, readNotes } from "./ipc.ts";
import { currentOverview, subscribe as onLive } from "./live.ts";

/** As many as Rust keeps per room, and of those without a room. */
const MAX_KEPT = 200;

/** What the page shows: the connected room's notifications and those without a room, newest first. */
export type Notes = { entries: RoomNote[]; unread: number };

/** All those heard of since the launch, by room, as saved. They are only ever added or marked as
 * read, so events and loads can come in any order. */
const heard = new Map<string | null, RoomNote[]>();
/** The ids being marked as read, one array per call: they show as read until Rust has answered. */
const marking = new Set<number[]>();

const connectedRoom = () => currentOverview()?.room_id ?? null;
/** The room whose notifications show. */
let room: string | null = null;
let current: Notes = { entries: [], unread: 0 };
const listeners = new Set<() => void>();

const newestFirst = (a: RoomNote, b: RoomNote) => b.id - a.id;

function show() {
	const read = new Set([...marking].flat());
	const entries = [...new Set([room, null])]
		.flatMap((r) => heard.get(r) ?? [])
		.map((n) => (read.has(n.id) ? { ...n, read: true } : n))
		.sort(newestFirst);
	current = { entries, unread: entries.filter((n) => !n.read).length };
	for (const l of listeners) l();
}

/** Keeps `notes`, whatever their room: the page can learn after them that it is the connected one. */
function add(notes: RoomNote[]) {
	for (const id of new Set(notes.map((n) => n.room))) {
		const byId = new Map(heard.get(id)?.map((n) => [n.id, n]));
		for (const n of notes.filter((n) => n.room === id))
			byId.set(n.id, { ...n, read: n.read || !!byId.get(n.id)?.read });
		heard.set(id, [...byId.values()].sort(newestFirst).slice(0, MAX_KEPT));
	}
	show();
}

const load = async () => add(await getNotes());

export const currentNotes = () => current;

export const useNotes = (): Notes =>
	useSyncExternalStore(subscribe, () => current);

function subscribe(l: () => void) {
	listeners.add(l);
	return () => {
		listeners.delete(l);
	};
}

/** Follows the notifications for as long as the app runs: call it once, at start. */
export async function followNotes(): Promise<void> {
	// The only place where new ones come in, as opposed to loaded ones.
	await onNote((n) => add([n]));
	room = connectedRoom();
	onLive(() => {
		if (connectedRoom() === room) return;
		room = connectedRoom();
		show();
		load().catch((e) => console.warn("notes failed", e));
	});
	await load();
}

/** Marks these as read, at once in the page. Rejects with a message if that can't be saved: those are
 * then unread again. */
export async function markRead(ids: number[]): Promise<void> {
	marking.add(ids);
	show();
	try {
		await readNotes(ids);
		for (const [id, notes] of heard)
			heard.set(
				id,
				notes.map((n) => (ids.includes(n.id) ? { ...n, read: true } : n)),
			);
	} finally {
		marking.delete(ids);
		show();
	}
}
