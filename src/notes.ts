import { useSyncExternalStore } from "react";
import {
	getNotes,
	getSystemNotes,
	onNote,
	type RoomNote,
	readNotes,
	setSystemNotes,
} from "./ipc.ts";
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
/** The ids of those that came in, as opposed to loaded, until `takeNew` gives them. */
const arrived = new Set<number>();
/** Time enough for the page to learn which room it is connected to. */
const NEW_MS = 10_000;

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

/** Whether `note` just came in. True only once, for its pop-up, and not for one of the room you had
 * left, when you come back to it later. */
export const takeNew = (note: RoomNote) =>
	arrived.delete(note.id) && Date.now() - note.time < NEW_MS;

/** Follows the notifications for as long as the app runs: call it once, at start. */
export async function followNotes(): Promise<void> {
	await onNote((n) => {
		arrived.add(n.id);
		add([n]);
	});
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

/** Whether the system shows the notifications too: as last switched, ahead of Rust while that is being
 * saved; null until it is read. `error`: why it couldn't be read, or the last switch saved. */
export type System = { on: boolean | null; error: string | null };
let system: System = { on: null, error: null };
/** What Rust has. */
let systemSaved: boolean | null = null;
let lastSave: Promise<void> = Promise.resolve();

function showSystem(now: System) {
	system = now;
	for (const l of listeners) l();
}

export const currentSystem = () => system;

export const useSystem = (): System =>
	useSyncExternalStore(subscribe, currentSystem);

/** Reads it from Rust, unless it is known: only this page changes it. */
export async function loadSystem(): Promise<void> {
	if (system.on !== null) return;
	let error: string | null = null;
	let on: boolean | null = null;
	try {
		on = await getSystemNotes();
	} catch (e) {
		error = String(e);
	}
	// Known, and maybe switched, since.
	if (system.on !== null) return;
	systemSaved = on;
	showSystem({ on, error });
}

/** Shows at once, and goes back if it can't be saved. One save at a time, so that the last one wins. */
export function switchSystem(on: boolean): Promise<void> {
	showSystem({ on, error: null });
	const save = lastSave.then(async () => {
		let error: string | null = null;
		try {
			await setSystemNotes(on);
			systemSaved = on;
		} catch (e) {
			error = String(e);
		}
		// Switched again since: that one tells.
		if (lastSave === save) showSystem({ on: systemSaved, error });
	});
	lastSave = save;
	return save;
}

/** The error was shown: it isn't any more the next time. */
export function toldSystem() {
	if (system.error !== null) showSystem({ ...system, error: null });
}

const POP_UPS = "pop_ups";

/** Whether new notifications pop up in the app, a choice of this page only. */
export function popUpsOn(): boolean {
	try {
		return localStorage.getItem(POP_UPS) !== "off";
	} catch {
		return true;
	}
}

export const usePopUps = () => useSyncExternalStore(subscribe, popUpsOn);

export function switchPopUps(on: boolean) {
	try {
		localStorage.setItem(POP_UPS, on ? "on" : "off");
	} catch {}
	for (const l of listeners) l();
}
