// Mocked Tauri backend for `pnpm dev:mock` and Playwright. Loaded only through a dynamic import
// in main.tsx when VITE_MOCK_IPC === "1", so it never ships in the production build.
// https://v2.tauri.app/develop/tests/mocking/
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import type {
	Overview,
	ProbeSlot,
	RoomProbe,
	RoomSummary,
	SaveRoomInput,
	SlotRow,
} from "../ipc.ts";

const NAMES = [
	"Gravi_Emerald",
	"Gravi_Zelda",
	"Ash",
	"Misty",
	"Brock",
	"Gary",
	"Link",
	"Zelda",
	"Samus",
	"Kirby",
	"Ness",
	"Lucas",
];
const GAMES = ["Pokemon Emerald", "A Link to the Past", "Super Metroid"];
const SLOTS: ProbeSlot[] = NAMES.map((name, i) => ({
	slot: i + 1,
	name,
	game: GAMES[i % GAMES.length],
}));
const PROBE: RoomProbe = { seed_name: "MOCKSEED", team: 0, slots: SLOTS };
const MY_SLOTS = ["Gravi_Emerald", "Gravi_Zelda"];

type MockRoom = RoomSummary & { slots: ProbeSlot[] };

/**
 * Mock state seeded from `?mockRooms=N&mockActive=1` (room-1 is the active one).
 * `mockNoKeyring=1` makes deleting a password room report an unavailable keyring.
 */
export function createMock(params: URLSearchParams) {
	const rooms: MockRoom[] = Array.from(
		{ length: Number(params.get("mockRooms") ?? 0) },
		(_, i) => ({
			id: `room-${i + 1}`,
			name: `Room ${i + 1}`,
			server: `archipelago.gg:3828${i}`,
			has_password: i % 2 === 0,
			seed_name: `SEED${i + 1}`,
			my_slots: MY_SLOTS,
			slots: SLOTS,
		}),
	);
	let active: string | null =
		params.get("mockActive") === "1" && rooms[0] ? rooms[0].id : null;
	const noKeyring = params.get("mockNoKeyring") === "1";
	let ticks = 0;
	let nextId = rooms.length + 1;
	/** Every command received, in order, for tests to inspect. */
	const calls: { cmd: string; args: unknown }[] = [];

	function overview(): Overview | null {
		const room = rooms.find((r) => r.id === active);
		if (!room) return null;
		const now = Date.now();
		return {
			room_id: room.id,
			seed_name: room.seed_name,
			banner: null,
			slots: room.slots.map((s, i): SlotRow => {
				const mine = room.my_slots.includes(s.name);
				const total = 100 + i * 10;
				const checked = Math.min(total, i * 7 + ticks * (i % 3));
				return {
					name: s.name,
					game: s.game,
					mine,
					state:
						i === 3
							? {
									kind: "Reconnecting",
									detail: { attempt: 2, retry_at: now + 5000 },
								}
							: i === 7
								? { kind: "Refused", detail: ["InvalidSlot"] }
								: { kind: "Connected" },
					checked,
					total,
					goal_status: i === 7 ? null : i === 5 ? 30 : 20,
					last_activity: checked > 0 ? now - i * 60_000 : null,
					items_received: mine ? 40 + ticks : null,
					last_item: mine ? { name: "Surf", sender: "Ash" } : null,
				};
			}),
		};
	}

	async function handle(cmd: string, args: unknown): Promise<unknown> {
		calls.push({ cmd, args });
		const a = (args ?? {}) as Record<string, unknown>;
		switch (cmd) {
			case "list_rooms":
				return {
					rooms: rooms.map(({ slots: _, ...summary }) => summary),
					active,
				};
			case "delete_room": {
				const i = rooms.findIndex((r) => r.id === a.id);
				const hadPassword = i >= 0 && rooms[i].has_password;
				if (i >= 0) rooms.splice(i, 1);
				if (active === a.id) active = null;
				return { keyring_unavailable: noKeyring && hadPassword };
			}
			case "probe_room":
				if (a.password === "wrong") throw { kind: "WrongPassword" };
				if (a.slot === "nobody") throw { kind: "UnknownSlot" };
				return PROBE;
			case "save_room": {
				const input = a.input as SaveRoomInput;
				if (input.password === "nokeyring")
					throw { kind: "SecretStoreUnavailable" };
				const id = `room-${nextId++}`;
				rooms.push({
					id,
					name: input.name,
					server: input.server,
					has_password: !!input.password,
					seed_name: input.seed_name,
					my_slots: input.my_slots,
					slots: input.slots,
				});
				active = id;
				return id;
			}
			case "activate_room":
				active = a.id as string;
				return null;
			case "disconnect_room":
				active = null;
				return null;
			case "get_overview":
				return overview();
			default:
				throw new Error(`mock ipc: unknown command ${cmd}`);
		}
	}

	return {
		calls,
		handle,
		/** Advances the counts and returns the active room's overview. */
		tick() {
			ticks++;
			return overview();
		},
		async emitTick() {
			const o = this.tick();
			if (o) await emit("overview", o);
		},
	};
}

export function installMockIpc() {
	const mock = createMock(new URLSearchParams(location.search));
	mockIPC(mock.handle, { shouldMockEvents: true });
	Object.assign(window, { __mockIpcCalls: mock.calls });
	setInterval(() => mock.emitTick(), 2000);
}
