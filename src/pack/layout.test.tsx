import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";
import { MOCK_PACK_UI, mockPackState, seedPack } from "../mock/pack.ts";
import { Layout } from "./layout.tsx";
import { MapStore } from "./mapview.ts";

function render(layouts: Record<string, unknown>, root: string) {
	const ui = { ...MOCK_PACK_UI, layouts };
	return renderToStaticMarkup(
		<Layout
			ctx={{
				ui,
				state: mockPackState(seedPack()),
				tabs: new Map(),
				maps: new MapStore(),
				hinted: new Map(),
				img: (p) => p,
				click: () => {},
				section: () => {},
			}}
			root={root}
		/>,
	);
}

test("a self-referencing layout key renders once with one warning", () => {
	const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	const html = render(
		{
			loop: {
				type: "group",
				header: "Loop",
				content: [
					{ type: "layout", key: "loop" },
					{ type: "layout", key: "loop" },
				],
			},
		},
		"loop",
	);
	expect(html.match(/<h3/g)).toHaveLength(1);
	expect(warn).toHaveBeenCalledTimes(1);
	expect(warn.mock.calls[0][0]).toMatch(/"loop" includes itself/);
	warn.mockRestore();
});

test("only the active tab is rendered, and unknown types warn once per kind", () => {
	const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	const html = render(
		{
			root: {
				type: "tabbed",
				tabs: [
					{ title: "A", content: { type: "item", item: "lamp" } },
					{ title: "B", content: { type: "item", item: "sword" } },
				],
			},
		},
		"root",
	);
	expect(html.match(/role="tabpanel"/g)).toHaveLength(1);
	expect(html).toContain('aria-label="Lantern"');
	expect(html).not.toContain('aria-label="Sword"');

	render(
		{
			root: {
				type: "array",
				content: [{ type: "fancy" }, { type: "fancy" }, { type: "text" }],
			},
		},
		"root",
	);
	expect(warn.mock.calls.map((c) => c[0])).toEqual([
		'Unsupported layout node type "fancy", not rendered',
		'Unsupported layout node type "text", not rendered',
	]);
	warn.mockRestore();
});

test("dropshadow is inherited from the parent unless a node sets it", () => {
	const html = render(
		{
			root: {
				type: "container",
				dropshadow: true,
				content: [
					{ type: "group", header: "A" },
					{ type: "group", header: "B", dropshadow: false },
				],
			},
		},
		"root",
	);
	expect(html.match(/rgba\(0, 0, 0, 0\.(\d+)\)/g)).toEqual([
		"rgba(0, 0, 0, 0.498)",
		"rgba(0, 0, 0, 0.29)",
	]);
});

test("a layout chain that doubles at each step stops at the node budget with one warning", () => {
	const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
	// l0 holds l1 twice, l1 holds l2 twice…: 2^16 items once expanded.
	const layouts: Record<string, unknown> = {
		l16: { type: "container", content: { type: "item", item: "lamp" } },
	};
	for (let i = 0; i < 16; i++)
		layouts[`l${i}`] = {
			type: "container",
			content: [
				{ type: "layout", key: `l${i + 1}` },
				{ type: "layout", key: `l${i + 1}` },
			],
		};
	const html = render(layouts, "l0");
	const nodes = html.match(/data-node="container"/g)?.length ?? 0;
	expect(nodes).toBeGreaterThan(1000);
	expect(nodes).toBeLessThanOrEqual(20000);
	expect(warn.mock.calls.filter((c) => /node budget/.test(c[0]))).toHaveLength(
		1,
	);
	warn.mockRestore();
});

test("an array or group grows when a child grows, as PopTracker's containers do", () => {
	const html = render(
		{
			maps: { type: "map", maps: [] },
			root: {
				type: "array",
				content: [
					{ type: "group", content: { type: "layout", key: "maps" } },
					{ type: "array", content: { type: "item", item: "lamp" } },
				],
			},
		},
		"root",
	);
	const cls = [
		...html.matchAll(
			/<(div|section) class="([^"]*)"[^>]*data-node="(array|group)"/g,
		),
	].map((m) => [m[3], m[2].split(" ").includes("flex-1")]);
	expect(cls).toEqual([
		["array", true],
		["group", true],
		["array", false],
	]);
});
