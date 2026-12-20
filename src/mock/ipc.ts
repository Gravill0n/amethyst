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

export type MockState = {
	rooms: MockRoom[];
	active: string | null;
	noKeyring: boolean;
	banner: Overview["banner"];
	ticks: number;
	nextId: number;
};

const BANNERS: Overview["banner"][] = [
	"PasswordRejected",
	"PasswordUnavailable",
];

/**
 * Mock state seeded from `?mockRooms=N&mockActive=1` (room-1 is the active one).
 * `mockNoKeyring=1` makes deleting a password room report an unavailable keyring.
 * `mockBanner=PasswordRejected|PasswordUnavailable` sets the active room's banner.
 */
export function seedMock(params: URLSearchParams): MockState {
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
	const banner = params.get("mockBanner") as Overview["banner"];
	return {
		rooms,
		active: params.get("mockActive") === "1" && rooms[0] ? rooms[0].id : null,
		noKeyring: params.get("mockNoKeyring") === "1",
		banner: BANNERS.includes(banner) ? banner : null,
		ticks: 0,
		nextId: rooms.length + 1,
	};
}

/** `state` is mutated in place, so callers can persist it. */
export function createMock(
	params: URLSearchParams,
	state: MockState = seedMock(params),
) {
	const s = state;
	/** Every command received, in order, for tests to inspect. */
	const calls: { cmd: string; args: unknown }[] = [];

	function overview(): Overview | null {
		const room = s.rooms.find((r) => r.id === s.active);
		if (!room) return null;
		const now = Date.now();
		return {
			room_id: room.id,
			seed_name: room.seed_name,
			banner: s.banner,
			// Like Rust: an unreadable password connects nothing, so there are no rows.
			slots: (s.banner === "PasswordUnavailable" ? [] : room.slots).map(
				(slot, i): SlotRow => {
					const mine = room.my_slots.includes(slot.name);
					const total = 100 + i * 10;
					const checked = Math.min(total, i * 7 + s.ticks * (i % 3));
					return {
						name: slot.name,
						game: slot.game,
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
						items_received: mine ? 40 + s.ticks : null,
						last_item: mine ? { name: "Surf", sender: "Ash" } : null,
					};
				},
			),
		};
	}

	async function handle(cmd: string, args: unknown): Promise<unknown> {
		calls.push({ cmd, args });
		const a = (args ?? {}) as Record<string, unknown>;
		switch (cmd) {
			case "list_rooms":
				return {
					rooms: s.rooms.map(({ slots: _, ...summary }) => summary),
					active: s.active,
				};
			case "delete_room": {
				const i = s.rooms.findIndex((r) => r.id === a.id);
				const hadPassword = i >= 0 && s.rooms[i].has_password;
				if (i >= 0) s.rooms.splice(i, 1);
				if (s.active === a.id) s.active = null;
				return { keyring_unavailable: s.noKeyring && hadPassword };
			}
			case "probe_room":
				if (a.password === "wrong") throw { kind: "WrongPassword" };
				if (a.slot === "nobody") throw { kind: "UnknownSlot" };
				return PROBE;
			case "save_room": {
				const input = a.input as SaveRoomInput;
				if (input.password === "nokeyring")
					throw { kind: "SecretStoreUnavailable" };
				const id = `room-${s.nextId++}`;
				s.rooms.push({
					id,
					name: input.name,
					server: input.server,
					has_password: !!input.password,
					seed_name: input.seed_name,
					my_slots: input.my_slots,
					slots: input.slots,
				});
				s.active = id;
				return id;
			}
			case "activate_room":
				if (!s.rooms.some((r) => r.id === a.id))
					throw new Error(`mock ipc: unknown room ${a.id}`);
				s.active = a.id as string;
				return null;
			case "disconnect_room":
				s.active = null;
				s.banner = null;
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
			s.ticks++;
			return overview();
		},
		async emitTick() {
			const o = this.tick();
			if (o) await emit("overview", o);
		},
	};
}

const STORAGE_KEY = "amethyst-mock-ipc";

/** Fresh state when the URL has `mock*` params, else the state saved before a reload. */
function loadState(params: URLSearchParams): MockState | undefined {
	if ([...params.keys()].some((k) => k.startsWith("mock"))) return undefined;
	try {
		return (
			JSON.parse(sessionStorage.getItem(STORAGE_KEY) ?? "null") ?? undefined
		);
	} catch {
		return undefined;
	}
}

export function installMockIpc() {
	const params = new URLSearchParams(location.search);
	const state = loadState(params) ?? seedMock(params);
	const mock = createMock(params, state);
	mockIPC(
		async (cmd, args) => {
			try {
				return await mock.handle(cmd, args);
			} finally {
				try {
					sessionStorage.setItem(STORAGE_KEY, JSON.stringify(state));
				} catch {
					// Storage unavailable: state just doesn't survive a reload.
				}
			}
		},
		{ shouldMockEvents: true },
	);
	Object.assign(window, { __mockIpcCalls: mock.calls });
	setInterval(() => mock.emitTick(), 2000);
}
