import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { getNotes, type RoomNote } from "./ipc.ts";
import { createMock } from "./mock/ipc.ts";

const ROOM_1 = "mockRooms=2&mockActive=1";

/** The mock backend, and the page's stores as at a launch, not started yet. `hold(cmd)` keeps back the
 * next answer to `cmd`, which stays as it was when the command came, until the function it gives is
 * called, with an error to fail it. */
async function start(params: string) {
	const mock = createMock(new URLSearchParams(params));
	const held = new Map<string, Promise<string | undefined>>();
	mockIPC(
		async (cmd, args) => {
			const wait = held.get(cmd);
			held.delete(cmd);
			const answer = structuredClone(await mock.handle(cmd, args));
			const error = await wait;
			if (error) throw error;
			return answer;
		},
		{ shouldMockEvents: true },
	);
	vi.resetModules();
	const live = await import("./live.ts");
	const notes = await import("./notes.ts");
	return {
		mock,
		live,
		notes,
		ids: () => notes.currentNotes().entries.map((n) => n.id),
		hold(cmd: string) {
			let release = (_error?: string) => {};
			held.set(cmd, new Promise((r) => (release = r)));
			return release;
		},
		/** Waits until `cmd` was called `n` times. */
		called: (cmd: string, n = 1) =>
			vi.waitFor(() =>
				expect(mock.calls.filter((c) => c.cmd === cmd)).toHaveLength(n),
			),
	};
}

/** As `start`, once both stores have loaded. */
async function started(params: string) {
	const page = await start(params);
	await page.live.followOverview();
	await page.notes.followNotes();
	return page;
}

const note = (id: number, more: Partial<RoomNote> = {}): RoomNote => ({
	room: "room-1",
	id,
	time: id,
	kind: "checks",
	slot: "Gravi_Emerald",
	title: "Gravi_Emerald",
	body: "1 new check",
	read: false,
	...more,
});

// mockIPC writes to `window`; Vitest runs in Node, so alias it to globalThis.
beforeEach(() => {
	vi.stubGlobal("window", globalThis);
	// For the mock's texts.
	vi.stubGlobal("localStorage", { getItem: () => "en", setItem() {} });
});
afterEach(() => {
	clearMocks();
	vi.unstubAllGlobals();
});

test("holds the saved notifications at start, then the new ones, newest first", async () => {
	const { mock, notes, ids } = await started(`${ROOM_1}&mockNotes=6`);
	const saved = await getNotes();
	expect(saved).toHaveLength(6);
	expect(notes.currentNotes()).toEqual({ entries: saved, unread: 3 });

	const added = await mock.emitNote();
	expect(ids()).toEqual([added.id, ...saved.map((n) => n.id)]);
	expect(notes.currentNotes().unread).toBe(4);
});

test("shows the connected room's whichever of the two stores loads first", async () => {
	const { mock, live, notes, ids } = await start(ROOM_1);
	await notes.followNotes();
	// Before the page knows which room is connected.
	const early = await mock.emitNote();
	expect(ids()).toEqual([]);

	await live.followOverview();
	expect(ids()).toEqual([early.id]);
});

test("one that comes during the load shows once, be it in the answer or not", async () => {
	const { mock, live, notes, ids, hold, called } = await start(ROOM_1);
	await live.followOverview();
	// Saved before Rust read the history, its event comes after.
	const inAnswer = mock.addNote();
	const answer = hold("get_notes");
	const loading = notes.followNotes();
	await called("get_notes");
	await emit("note", inAnswer);
	const after = await mock.emitNote();
	expect(ids()).toEqual([after.id, inAnswer.id]);

	answer();
	await loading;
	expect(ids()).toEqual([after.id, inAnswer.id]);
	expect(notes.currentNotes().unread).toBe(2);
});

test("only what came in is new, once, and not for long", async () => {
	const { mock, live, notes } = await started(`${ROOM_1}&mockNotes=6`);
	const taken = () =>
		notes
			.currentNotes()
			.entries.filter(notes.takeNew)
			.map((n) => n.id);
	expect(taken()).toEqual([]);
	const added = await mock.emitNote();
	expect(taken()).toEqual([added.id]);
	expect(taken()).toEqual([]);

	// From the room that was just left; then back there, soon or a minute later.
	await live.connect("room-2");
	const [soon, late] = [Date.now(), Date.now() - 60_000];
	await emit("note", note(soon));
	await emit("note", note(late));
	expect(taken()).toEqual([]);
	await live.connect("room-1");
	expect(taken()).toEqual([soon]);
});

test("ignores the events of another room, not those of no room", async () => {
	const { ids } = await started(ROOM_1);
	await emit("note", note(1, { room: "room-2" }));
	await emit("note", note(2, { room: null, kind: "keyring", slot: null }));
	expect(ids()).toEqual([2]);
});

test("another room's list replaces this one's, but for those of no room", async () => {
	const { mock, live, ids } = await started(ROOM_1);
	const other = mock.addNote({ room: "room-2" });
	const first = await mock.emitNote();
	const none = await mock.emitNote({ room: null });
	expect(ids()).toEqual([none.id, first.id]);

	await live.connect("room-2");
	await vi.waitFor(() => expect(ids()).toEqual([none.id, other.id]));

	await live.disconnect();
	expect(ids()).toEqual([none.id]);

	await live.connect("room-1");
	expect(ids()).toEqual([none.id, first.id]);
});

test("one of the new room that comes before the page shows that room isn't lost", async () => {
	const { mock, live, ids, hold, called } = await started(ROOM_1);
	const overview = hold("get_overview");
	const connecting = live.connect("room-2");
	await called("get_overview", 2);
	// Rust couldn't save it, so no load will give it.
	await emit("note", note(1, { room: "room-2" }));
	expect(ids()).toEqual([]);

	overview();
	await connecting;
	expect(ids()).toEqual([1]);
	await mock.emitNote();
	expect(ids()).toHaveLength(2);
});

test("a load that answers late for the previous room doesn't show its list", async () => {
	const { mock, live, notes, ids, hold, called } = await start(ROOM_1);
	await live.followOverview();
	mock.addNote();
	const other = mock.addNote({ room: "room-2" });
	const late = hold("get_notes");
	const loading = notes.followNotes();
	await called("get_notes");

	await live.connect("room-2");
	await vi.waitFor(() => expect(ids()).toEqual([other.id]));
	late();
	await loading;
	expect(ids()).toEqual([other.id]);
});

test("markRead counts at once and sends exactly those ids", async () => {
	const { mock, notes, hold } = await started(`${ROOM_1}&mockNotes=6`);
	const [first, second] = notes.currentNotes().entries;
	const saved = hold("read_notes");
	const marking = notes.markRead([first.id, second.id]);
	expect(notes.currentNotes().unread).toBe(1);
	expect(notes.currentNotes().entries[0]).toEqual({ ...first, read: true });

	saved();
	await marking;
	expect(notes.currentNotes().unread).toBe(1);
	expect(mock.calls.filter((c) => c.cmd === "read_notes")).toEqual([
		{ cmd: "read_notes", args: { ids: [first.id, second.id] } },
	]);
});

test("one marked as read during a load stays read", async () => {
	const { mock, live, notes, hold, called } = await start(ROOM_1);
	await live.followOverview();
	const answer = hold("get_notes");
	const first = mock.addNote();
	const loading = notes.followNotes();
	await called("get_notes");
	await emit("note", first);
	await notes.markRead([first.id]);

	// Read from the file before it was marked.
	answer();
	await loading;
	expect(notes.currentNotes()).toEqual({
		entries: [{ ...first, read: true }],
		unread: 0,
	});
});

test("one that couldn't be marked as read is unread again", async () => {
	const { notes, hold } = await started(`${ROOM_1}&mockNotes=6`);
	const [first, second] = notes.currentNotes().entries;
	const fail = hold("read_notes");
	const failing = notes.markRead([first.id, second.id]);
	// This one is saved meanwhile.
	await notes.markRead([second.id]);
	fail("could not save the notifications");

	await expect(failing).rejects.toBe("could not save the notifications");
	const { entries, unread } = notes.currentNotes();
	expect(entries.slice(0, 2).map((n) => n.read)).toEqual([false, true]);
	expect(unread).toBe(2);
});

test("keeps the newest 200 of the room, and those of no room beside them", async () => {
	const { mock, ids } = await started(`${ROOM_1}&mockNotes=200`);
	const none = await mock.emitNote({ room: null });
	const added = [await mock.emitNote(), await mock.emitNote()];
	expect(ids()).toHaveLength(201);
	expect(ids().slice(0, 3)).toEqual([added[1].id, added[0].id, none.id]);
	expect(ids()).toEqual((await getNotes()).map((n) => n.id));
});

test("a failed load keeps what is shown", async () => {
	const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	const { mock, live, ids, hold } = await started(ROOM_1);
	const none = await mock.emitNote({ room: null });
	hold("get_notes")("no answer");
	await live.connect("room-2");
	await vi.waitFor(() => expect(warn).toHaveBeenCalledOnce());
	expect(ids()).toEqual([none.id]);
	warn.mockRestore();
});

test("an update of the same room changes nothing", async () => {
	const { mock, notes, called } = await started(`${ROOM_1}&mockNotes=6`);
	const before = notes.currentNotes();
	await mock.emitTick();
	expect(notes.currentNotes()).toBe(before);
	await called("get_notes");
});

test("system notifications: off at first, then as last switched", async () => {
	const { mock, notes } = await start("");
	expect(notes.currentSystem()).toEqual({ on: null, error: null });
	await notes.loadSystem();
	expect(notes.currentSystem()).toEqual({ on: false, error: null });
	const save = notes.switchSystem(true);
	expect(notes.currentSystem().on).toBe(true);
	await save;
	expect(await mock.handle("get_system_notes", {})).toBe(true);
	expect(notes.currentSystem()).toEqual({ on: true, error: null });
});

test("a switch of the system notifications that can't be saved goes back and says why, until told", async () => {
	const { notes, hold } = await start("");
	await notes.loadSystem();
	const fail = hold("set_system_notes");
	const save = notes.switchSystem(true);
	fail("disk full");
	await save;
	expect(notes.currentSystem()).toEqual({ on: false, error: "disk full" });
	notes.toldSystem();
	expect(notes.currentSystem()).toEqual({ on: false, error: null });
});

test("quick switches of the system notifications are saved in order, and the last one shows", async () => {
	const { notes, hold, called, mock } = await start("");
	await notes.loadSystem();
	const first = hold("set_system_notes");
	notes.switchSystem(true);
	const last = notes.switchSystem(false);
	await called("set_system_notes");
	expect(notes.currentSystem().on).toBe(false);
	first("disk full");
	await last;
	expect(
		mock.calls.filter((c) => c.cmd === "set_system_notes").map((c) => c.args),
	).toEqual([{ on: true }, { on: false }]);
	// What failed was no longer wanted.
	expect(notes.currentSystem()).toEqual({ on: false, error: null });
});

test("system notifications that couldn't be read are read again, never over a switch", async () => {
	const { notes, hold } = await start("");
	const fail = hold("get_system_notes");
	const load = notes.loadSystem();
	fail("no answer");
	await load;
	expect(notes.currentSystem()).toEqual({ on: null, error: "no answer" });

	const late = hold("get_system_notes");
	const second = notes.loadSystem();
	await notes.loadSystem();
	await notes.switchSystem(true);
	late();
	await second;
	expect(notes.currentSystem()).toEqual({ on: true, error: null });
});

test("pop-ups are on unless switched off", async () => {
	const { notes } = await start("");
	const saved = new Map<string, string>();
	vi.stubGlobal("localStorage", {
		getItem: (k: string) => saved.get(k) ?? null,
		setItem: (k: string, v: string) => saved.set(k, v),
	});
	expect(notes.popUpsOn()).toBe(true);
	notes.switchPopUps(false);
	expect(notes.popUpsOn()).toBe(false);
	notes.switchPopUps(true);
	expect(notes.popUpsOn()).toBe(true);
	for (const key of saved.keys()) saved.set(key, "bad");
	expect(notes.popUpsOn()).toBe(true);
	vi.stubGlobal("localStorage", {
		getItem() {
			throw new Error("blocked");
		},
		setItem() {},
	});
	expect(notes.popUpsOn()).toBe(true);
});
