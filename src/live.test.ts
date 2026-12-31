import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Overview } from "./ipc.ts";
import { createMock } from "./mock/ipc.ts";

type Handle = ReturnType<typeof createMock>["handle"];

/** The mock backend with two rooms, the first one connected, and a fresh `live.ts`. `wrap` can
 * delay or fail a command. */
async function start(wrap: (handle: Handle) => Handle = (h) => h) {
	const mock = createMock(new URLSearchParams("mockRooms=2&mockActive=1"));
	const handle = wrap(mock.handle);
	mockIPC((cmd, args) => handle(cmd, args), { shouldMockEvents: true });
	vi.resetModules();
	const live = await import("./live.ts");
	return { mock, live };
}

/** The connected room's overview, changed by `more`, as Rust would send it. */
function overview(
	mock: ReturnType<typeof createMock>,
	more: Partial<Overview> = {},
): Overview {
	const o = mock.overview();
	if (!o) throw new Error("no connected room");
	return { ...o, ...more };
}

// mockIPC writes to `window`; Vitest runs in Node, so alias it to globalThis.
beforeEach(() => {
	vi.stubGlobal("window", globalThis);
});
afterEach(() => {
	clearMocks();
	vi.unstubAllGlobals();
});

test("shows the connected room at start, then its events", async () => {
	const { mock, live } = await start();
	await live.followOverview();
	expect(live.currentOverview()?.room_id).toBe("room-1");

	await emit("overview", overview(mock, { seed_name: "NEWER" }));
	expect(live.currentOverview()?.seed_name).toBe("NEWER");
});

test("ignores an event of another room or of an earlier run of this one", async () => {
	const { mock, live } = await start();
	await live.followOverview();
	const before = live.currentOverview();

	await emit("overview", overview(mock, { room_id: "room-2", runner: 9 }));
	await emit("overview", overview(mock, { runner: 0 }));
	expect(live.currentOverview()).toBe(before);
});

test("shows no room once disconnected, whatever comes late", async () => {
	const { mock, live } = await start();
	await live.followOverview();
	const late = overview(mock);

	await live.disconnect();
	expect(live.currentOverview()).toBeNull();
	await emit("overview", late);
	expect(live.currentOverview()).toBeNull();
});

test("a load that started before the disconnection doesn't bring the room back", async () => {
	let answer = () => {};
	const { mock, live } = await start((handle) => async (cmd, args) => {
		const res = await handle(cmd, args);
		if (cmd === "get_overview") await new Promise<void>((r) => (answer = r));
		return res;
	});
	const loading = live.loadOverview();
	await vi.waitFor(() => expect(mock.calls).toHaveLength(1));
	await live.disconnect();
	answer();

	expect(await loading).toBeNull();
	expect(live.currentOverview()).toBeNull();
});

test("a failed disconnection keeps the room", async () => {
	const { live } = await start((handle) => async (cmd, args) => {
		if (cmd === "disconnect_room") throw "could not save rooms.json";
		return handle(cmd, args);
	});
	await live.followOverview();

	await expect(live.disconnect()).rejects.toBe("could not save rooms.json");
	expect(live.currentOverview()?.room_id).toBe("room-1");
});

test("an event that comes during a load is newer than its answer", async () => {
	const { live } = await start((handle) => async (cmd, args) => {
		const res = await handle(cmd, args);
		if (cmd === "get_overview")
			await emit("overview", { ...(res as Overview), seed_name: "NEWER" });
		return res;
	});
	await live.followOverview();
	expect(live.currentOverview()?.seed_name).toBe("NEWER");
});

test("loading connects nothing; connecting replaces the room", async () => {
	const { mock, live } = await start();
	await live.followOverview();
	await live.loadOverview();
	expect(mock.calls.map((c) => c.cmd)).not.toContain("activate_room");

	await live.connect("room-2");
	expect(mock.calls).toContainEqual({
		cmd: "activate_room",
		args: { id: "room-2" },
	});
	expect(live.currentOverview()?.room_id).toBe("room-2");
});
