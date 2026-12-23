// An invented pack for the mock's Pokemon Emerald slot: small layouts covering every node type
// the Tracker tab renders, two maps, locations and SVG images built here (nothing in public/).
// Loaded only by src/mock/ipc.ts, so it never ships in the production build.
import type { Hint, ItemButton, ItemUi, PackState, PackUi } from "../ipc.ts";

const svg = (w: number, h: number, body: string) =>
	`data:image/svg+xml,${encodeURIComponent(
		`<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${body}</svg>`,
	)}`;
const icon = (fill: string, label: string) =>
	svg(
		32,
		32,
		`<rect x="2" y="2" width="28" height="28" rx="6" fill="${fill}"/><text x="16" y="21" font-family="sans-serif" font-size="13" font-weight="bold" text-anchor="middle" fill="#fff">${label}</text>`,
	);
/** A labelled map with a 100 px grid, so zoom and pan are visible. */
function mapImage(w: number, h: number, ground: string, label: string) {
	const lines = [];
	for (let x = 100; x < w; x += 100)
		lines.push(`<path d="M${x} 0V${h}" stroke="#0003"/>`);
	for (let y = 100; y < h; y += 100)
		lines.push(`<path d="M0 ${y}H${w}" stroke="#0003"/>`);
	return svg(
		w,
		h,
		`<rect width="${w}" height="${h}" fill="${ground}"/>${lines.join("")}<path d="M0 ${h * 0.7}C${w * 0.3} ${h * 0.5} ${w * 0.6} ${h * 0.9} ${w} ${h * 0.6}" stroke="#3b82f6" stroke-width="18" fill="none"/><text x="${w / 2}" y="40" font-family="sans-serif" font-size="28" text-anchor="middle" fill="#fff">${label}</text>`,
	);
}

const IMAGES: Record<string, string> = {
	"images/items/lamp.png": icon("#d97706", "L"),
	"images/items/sword1.png": icon("#64748b", "S1"),
	"images/items/sword2.png": icon("#2563eb", "S2"),
	"images/items/sword3.png": icon("#9333ea", "S3"),
	"images/items/potion.png": icon("#dc2626", "P"),
	"images/items/badge.png": icon("#ca8a04", "B"),
	"images/items/key.png": icon("#0d9488", "K"),
	"images/items/hard.png": icon("#be123c", "H"),
	"images/chest.png": icon("#92400e", "C"),
	"images/chest_open.png": icon("#78716c", "c"),
	"images/maps/overworld.png": mapImage(800, 600, "#4d7c0f", "Overworld"),
	"images/maps/cave.png": mapImage(600, 400, "#44403c", "Cave"),
};
/** Undecodable, so it fails to load like the pack scheme's 404. */
const MISSING_IMAGE = "data:image/png;base64,AAAA";

/** The mocked `convertFileSrc(…, "pack")`: `<runner>/<slot>/<path>` to its data URI. */
export function mockPackImage(src: string): string {
	const path = src.replace(/^[^/]*\/[^/]*\//, "").replace(/^\//, "");
	return IMAGES[path] ?? MISSING_IMAGE;
}

type Kind = "toggle" | "progressive" | "consumable";
const ITEMS: Record<
	string,
	{ name: string; kind: Kind; imgs: string[]; max?: number }
> = {
	lamp: { name: "Lantern", kind: "toggle", imgs: ["images/items/lamp.png"] },
	sword: {
		name: "Sword",
		kind: "progressive",
		imgs: [1, 2, 3].map((n) => `images/items/sword${n}.png`),
	},
	potion: {
		name: "Potion",
		kind: "consumable",
		imgs: ["images/items/potion.png"],
		max: 5,
	},
	badge: { name: "Badge", kind: "toggle", imgs: ["images/items/badge.png"] },
	key: { name: "Old Key", kind: "toggle", imgs: ["images/items/key.png"] },
	opt_hard: {
		name: "Hard Mode",
		kind: "toggle",
		imgs: ["images/items/hard.png"],
	},
};

const item = (code: string) => ({ type: "item", item: code });
const section = (
	name: string,
	count: number,
	real: number,
	extra: Partial<PackUi["locations"][string]["sections"][number]> = {},
) => ({
	name,
	count,
	hosted: [],
	img: null,
	opened_img: null,
	overlay_bg: null,
	real,
	...extra,
});
const pin = (location: string, x: number, y: number) => ({
	location,
	x,
	y,
	size: 24,
	border: 2,
	shape: null,
});

export const MOCK_PACK_UI: PackUi = {
	rev: 1,
	root: "tracker_default",
	settings: "settings_popup",
	layouts: {
		tracker_default: {
			type: "container",
			background: "#202020",
			content: {
				type: "dock",
				content: [
					{ type: "layout", key: "item_column", dock: "left" },
					{
						// The maps inside an array, as Explorers of Sky has them: the array grows.
						type: "array",
						orientation: "vertical",
						margin: "0,0",
						content: {
							type: "tabbed",
							background: "#ff1e293b",
							tabs: [
								{
									title: "Overworld",
									content: { type: "map", maps: ["overworld"] },
								},
								{
									title: "Cave",
									icon: "images/items/lamp.png",
									content: { type: "map", maps: ["cave"] },
								},
							],
						},
					},
				],
			},
		},
		item_column: {
			type: "array",
			orientation: "vertical",
			margin: "4,4",
			content: [
				{
					type: "group",
					header: "Items",
					content: {
						type: "itemgrid",
						item_margin: "2,2",
						rows: [
							["lamp", "sword"],
							["potion", "badge"],
						],
					},
				},
				{
					type: "group",
					header: "Key Items",
					content: {
						type: "canvas",
						width: 80,
						height: 40,
						content: [{ ...item("key"), canvas_left: 4, canvas_top: 4 }],
					},
				},
				// Deliberately unsupported: renders nothing and warns once.
				{ type: "recentpins" },
			],
		},
		settings_popup: {
			type: "group",
			header: "Options",
			content: item("opt_hard"),
		},
	},
	smooth: { items: true, maps: true },
	disabled_filter: "grey",
	maps: {
		overworld: {
			img: "images/maps/overworld.png",
			location_size: 24,
			location_border_thickness: 2,
			location_shape: null,
		},
		cave: {
			img: "images/maps/cave.png",
			location_size: 24,
			location_border_thickness: 2,
			location_shape: "diamond",
		},
	},
	pins: {
		overworld: [
			pin("Overworld/Hut", 150, 140),
			pin("Overworld/Tower", 620, 220),
			pin("Overworld/Grove", 400, 480),
			pin("Overworld/Ruins", 250, 380),
			pin("Overworld/Well", 560, 420),
			pin("Overworld/Shrine", 700, 520),
		],
		cave: [{ ...pin("Cave/Depths", 300, 200), shape: "diamond" }],
	},
	locations: {
		"Overworld/Hut": {
			name: "Hut",
			sections: [
				// Its opened image is not in the pack: the default chest shows.
				section("Bed", 1, 0, {
					hosted: ["key"],
					opened_img: "images/missing_open.png",
				}),
				section("Shelf", 3, 1, {
					img: "images/chest.png",
					opened_img: "images/chest_open.png",
					overlay_bg: "#202020",
				}),
			],
		},
		// Its first section is a `ref` to Cave/Depths/Chest, so it shows (and clicks) that one.
		"Overworld/Tower": {
			name: "Tower",
			sections: [section("Chest", 2, 3), section("Secret", 1, 2)],
		},
		"Overworld/Grove": { name: "Grove", sections: [section("Stump", 1, 4)] },
		"Cave/Depths": { name: "Depths", sections: [section("Chest", 2, 3)] },
		// A split pin until a tick makes its vault reachable.
		"Overworld/Ruins": {
			name: "Ruins",
			sections: [section("Gate", 1, 5), section("Vault", 1, 6)],
		},
		"Overworld/Well": { name: "Well", sections: [section("Bucket", 1, 7)] },
		// Its only section is never visible: no pin.
		"Overworld/Shrine": { name: "Shrine", sections: [section("Altar", 1, 8)] },
	},
};

/** The settings option swaps the item column (a new `ui_rev`), as Platinum's and Celeste's do. */
export function mockPackUi(st: MockPackState): PackUi {
	if (!st.items.opt_hard.active) return MOCK_PACK_UI;
	const column = MOCK_PACK_UI.layouts.item_column as { content: unknown[] };
	return {
		...MOCK_PACK_UI,
		rev: MOCK_PACK_UI.rev + 1,
		layouts: {
			...MOCK_PACK_UI.layouts,
			item_column: {
				...column,
				content: [
					...column.content,
					{ type: "group", header: "Hard Mode", content: item("opt_hard") },
				],
			},
		},
	};
}

export type MockPackState = {
	rev: number;
	items: Record<string, { active: boolean; stage: number; count: number }>;
	/** Cleared chests per section index. */
	cleared: number[];
	/** Overridden items (`item:<code>`) and sections (`section:<index>`). */
	pinned: string[];
	hints: Hint[];
	/** Set by `__mockTick`: the ruins' vault becomes reachable. */
	reached?: boolean;
};

export function seedPack(): MockPackState {
	const items = Object.fromEntries(
		Object.keys(ITEMS).map((code) => [
			code,
			{ active: false, stage: 0, count: 0 },
		]),
	);
	items.sword.active = true;
	items.potion = { active: true, stage: 0, count: 2 };
	return {
		rev: 2,
		items,
		cleared: [0, 0, 0, 0, 0, 0, 0, 1, 0],
		pinned: [],
		hints: [],
	};
}

// Levels as rules.rs numbers them: None 0, Inspect 3, SequenceBreak 5, Normal 6, Cleared 7.
const SECTIONS: {
	count: number;
	level: (st: MockPackState) => number;
	visible?: (st: MockPackState) => boolean;
	highlight?: number;
}[] = [
	{ count: 1, level: () => 6 },
	{ count: 3, level: () => 6 },
	// Hidden unless the settings option is on.
	{ count: 1, level: () => 5, visible: (st) => st.items.opt_hard.active },
	{ count: 2, level: (st) => (st.items.lamp.active ? 6 : 0) },
	{ count: 1, level: () => 3, highlight: 1 },
	{ count: 1, level: () => 6 },
	{ count: 1, level: (st) => (st.reached ? 6 : 0) },
	{ count: 1, level: () => 6 },
	{ count: 1, level: () => 6, visible: () => false },
];

function itemUi(code: string, st: MockPackState): ItemUi {
	const def = ITEMS[code];
	const { active, stage, count } = st.items[code];
	const on = def.kind === "consumable" ? count > 0 : active;
	const img = def.imgs[def.kind === "progressive" ? stage : 0];
	return {
		name: def.name,
		icon: on ? img : `${img}:@disabled`,
		overlay: def.kind === "consumable" && count ? String(count) : "",
		overlay_color: count && count === def.max ? "#1fff1f" : "#dcdcdc",
		overlay_bg: "",
		overlay_align: "right",
		overlay_font_size: 0,
		overridden: st.pinned.includes(`item:${code}`),
	};
}

export function mockPackState(st: MockPackState): PackState {
	const sections = SECTIONS.map((sec, i): PackState["sections"][number] => {
		const available = sec.count - (st.cleared[i] ?? 0);
		return [
			available,
			available ? sec.level(st) : 7,
			sec.visible?.(st) ?? true,
			sec.highlight ?? 0,
			sec.level(st),
		];
	});
	// Like rules.rs pin_state/pin_highlight over the pin's visible sections.
	const pins = Object.fromEntries(
		Object.entries(MOCK_PACK_UI.pins).map(([map, list]) => [
			map,
			list.map(({ location }): [number, number] => {
				const shown = MOCK_PACK_UI.locations[location].sections
					.map((x) => sections[x.real])
					.filter(([, , visible]) => visible);
				if (!shown.length) return [-1, 0];
				const open = shown.filter(([available]) => available > 0);
				const bits = open.reduce(
					(b, [, level]) =>
						b | (level === 6 ? 1 : level === 0 ? 2 : level === 3 ? 8 : 4),
					0,
				);
				return [bits, Math.max(0, ...open.map(([, , , h]) => h))];
			}),
		]),
	);
	return {
		rev: st.rev,
		ui_rev: mockPackUi(st).rev,
		items: Object.fromEntries(
			Object.keys(ITEMS).map((code) => [code, itemUi(code, st)]),
		),
		sections,
		pins,
		overrides: st.pinned.length,
		hints: st.hints,
	};
}

function pinChange(st: MockPackState, key: string) {
	if (!st.pinned.includes(key)) st.pinned.push(key);
	st.rev++;
}

/** PopTracker's click actions, simplified: toggles allow disabling, the sword loops. */
export function mockClickItem(
	st: MockPackState,
	code: string,
	button: ItemButton,
) {
	const def = ITEMS[code];
	const cur = st.items[code];
	if (!def || !cur) return;
	const up = button === "Left" || button === "Forward";
	const down = button === "Right" || button === "Back";
	const next = { ...cur };
	if (def.kind === "toggle") next.active = up || (!down && !cur.active);
	else if (def.kind === "progressive") {
		const n = def.imgs.length;
		next.stage = (cur.stage + (down ? n - 1 : 1)) % n;
	} else if (up) next.count = Math.min(def.max ?? 0, cur.count + 1);
	else if (down) next.count = Math.max(0, cur.count - 1);
	if (JSON.stringify(next) === JSON.stringify(cur)) return;
	st.items[code] = next;
	pinChange(st, `item:${code}`);
}

/** Left clears one chest, Right un-clears one; an unknown section is a no-op, like Rust. */
export function mockClickSection(
	st: MockPackState,
	location: string,
	index: number,
	button: "Left" | "Right",
) {
	const sec = MOCK_PACK_UI.locations[location]?.sections[index];
	if (!sec) return;
	const cleared = st.cleared[sec.real];
	const next = button === "Left" ? cleared + 1 : cleared - 1;
	if (next < 0 || next > sec.count) return;
	st.cleared[sec.real] = next;
	pinChange(st, `section:${sec.real}`);
}

/** Back to the AP data (the seed); hints stay. */
export function mockResetOverrides(st: MockPackState) {
	Object.assign(st, { ...seedPack(), rev: st.rev + 1, hints: st.hints });
}

/** `Tracker:UiHint`: the last 64 are kept. */
export function mockPushHint(st: MockPackState, name: string, value: string) {
	const seq = (st.hints.at(-1)?.seq ?? 0) + 1;
	st.hints = [...st.hints, { seq, name, value }].slice(-64);
	st.rev++;
}
