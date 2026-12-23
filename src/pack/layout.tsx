// PopTracker 0.35.4 layout nodes (`TrackerView::addLayoutNode`, ui/trackerview.cpp:685-1124) as
// React: containers, items and maps.
import {
	type CSSProperties,
	createContext,
	type KeyboardEvent,
	type ReactNode,
	useContext,
	useId,
	useLayoutEffect,
	useMemo,
	useState,
} from "react";
import type { ItemButton, PackState, PackUi } from "../ipc.ts";
import { Item, type ItemProps } from "./item.tsx";
import { MapView } from "./map.tsx";
import type { MapStore } from "./mapview.ts";
import type { SectionButton } from "./popover.tsx";
import {
	color,
	hAlign,
	int,
	itemSize,
	margin,
	maxSize,
	size,
	vAlign,
} from "./style.ts";

type Node = Record<string, unknown>;

/** What every node reads: the pack, its state, and the active tab per `tabbed` path (kept here
 * so a tab's choice survives its parent tab being unmounted). */
export type LayoutCtx = {
	ui: PackUi;
	state: PackState;
	tabs: Map<string, number>;
	/** Zoom and pan per map instance, for the same reason. */
	maps: MapStore;
	/** The last `state.hints` seq each target (`tab:<path>`, `map:<instance>`) applied, so a
	 * hint applies once, and when its target mounts if it came while unmounted. */
	hinted: Map<string, number>;
	/** A pack image path as a URL. */
	img: (path: string) => string;
	click: (code: string, button: ItemButton) => void;
	/** A chest click in a location popover. */
	section: (location: string, index: number, button: SectionButton) => void;
};
const Ctx = createContext<LayoutCtx | null>(null);
const useLayout = () => useContext(Ctx) as LayoutCtx;

const warned = new Set<string>();
/** One `console.warn` per kind for the page's lifetime. */
export function warnOnce(kind: string, msg: string) {
	if (warned.has(kind)) return;
	warned.add(kind);
	console.warn(msg);
}

/** PopTracker gives up past this depth ("Layout depth too high!"). */
const MAX_DEPTH = 63;
/** Our own cap on distinct nodes per layout: layouts that each include the next twice expand
 * to 2^depth nodes, which would freeze the page well under MAX_DEPTH. */
const MAX_NODES = 20000;

const isNode = (v: unknown): v is Node =>
	typeof v === "object" && v !== null && !Array.isArray(v);
/** `content` as a list: one object or an array of them. */
const children = (n: Node): Node[] =>
	Array.isArray(n.content)
		? n.content.filter(isNode)
		: isNode(n.content)
			? [n.content]
			: [];
const str = (v: unknown) => (typeof v === "string" ? v : "");

type At = {
	/** Rendered type of the parent (a `layout` ref is replaced by its target). */
	parent: string;
	path: string;
	depth: number;
	/** Layout keys being expanded above this node. */
	keys: readonly string[];
	/** `dropshadow`, inherited from the parent unless the node sets it. */
	shadow: boolean;
	/** Paths rendered so far under this root, shared by the whole tree (the node budget). Paths,
	 * not a counter, so a subtree rendering again costs nothing. */
	seen: Set<string>;
};

/** The root: layout `root` of the pack, filling the area it is given. */
export function Layout({ ctx, root }: { ctx: LayoutCtx; root: string }) {
	// biome-ignore lint/correctness/useExhaustiveDependencies: a new budget for each UI and root.
	const seen = useMemo(() => new Set<string>(), [ctx.ui, root]);
	return (
		<Ctx.Provider value={ctx}>
			<LayoutNode
				node={{ type: "layout", key: root }}
				at={{
					parent: "",
					path: "",
					depth: 0,
					keys: [],
					shadow: false,
					seen,
				}}
			/>
		</Ctx.Provider>
	);
}

/** A whole block that grows in its flex parent. */
const GROW = "flex min-h-0 min-w-0 flex-1 flex-col";

/** `grows` per node object; a new UI brings new objects. */
const growCache = new WeakMap<Node, boolean>();

/** Whether `node` grows into free space, as PopTracker sizes it: maps, containers, tabs and docks
 * always (trackerview.cpp:704,773,920; dock.cpp:167), an array or a group when one of its
 * children does (`Container::addChild`, container.h:22-26), items, grids and canvases never. */
function grows(
	node: Node,
	layouts: Record<string, unknown>,
	keys: readonly string[] = [],
): boolean {
	const hit = growCache.get(node);
	if (hit !== undefined) return hit;
	const type = str(node.type);
	let g = false;
	if (["map", "container", "tabbed", "dock", "recentpins"].includes(type))
		g = true;
	else if (type === "layout") {
		const key = str(node.key);
		const target = layouts[key];
		// A cycle doesn't grow; not cached, as it depends on the path.
		if (keys.includes(key) || keys.length >= MAX_DEPTH) return false;
		g = isNode(target) && grows(target, layouts, [...keys, key]);
	} else if (type === "array" || type === "group")
		g = children(node).some((n) => grows(n, layouts, keys));
	growCache.set(node, g);
	return g;
}

function LayoutNode({ node, at }: { node: Node; at: At }): ReactNode {
	const { ui } = useLayout();
	if (at.depth > MAX_DEPTH) {
		warnOnce("depth", "Layout depth too high!");
		return null;
	}
	if (!at.seen.has(at.path)) {
		if (at.seen.size >= MAX_NODES) {
			warnOnce("nodes", `Layout node budget (${MAX_NODES}) exceeded`);
			return null;
		}
		at.seen.add(at.path);
	}
	const type = str(node.type);
	if (type === "layout") {
		const key = str(node.key);
		if (at.keys.includes(key)) {
			warnOnce(`cycle:${key}`, `Layout "${key}" includes itself`);
			return null;
		}
		const target = ui.layouts[key];
		if (!isNode(target)) {
			warnOnce(`key:${key}`, `Unknown layout "${key}"`);
			return null;
		}
		return (
			<LayoutNode
				node={target}
				at={{ ...at, depth: at.depth + 1, keys: [...at.keys, key] }}
			/>
		);
	}

	const kids = children(node);
	const shadow =
		typeof node.dropshadow === "boolean" ? node.dropshadow : at.shadow;
	const sub = (n: Node, i: number) => (
		<LayoutNode
			key={i}
			node={n}
			at={{
				parent: type,
				path: `${at.path}/${i}`,
				depth: at.depth + 1,
				keys: at.keys,
				shadow,
				seen: at.seen,
			}}
		/>
	);
	const m = margin(type, at.parent, node.margin);
	const style: CSSProperties = {
		backgroundColor: color(node.background) ?? undefined,
		// `margin` is left, top, right, bottom; CSS is top, right, bottom, left.
		...(m && { margin: `${m[1]}px ${m[2]}px ${m[3]}px ${m[0]}px` }),
	};

	switch (type) {
		case "container":
			return (
				<div className={GROW} style={style} data-node={type}>
					{kids.map(sub)}
				</div>
			);
		case "dock":
			return (
				<Dock
					style={{ ...style, ...maxSize(node) }}
					items={kids.map((n, i) => ({ dock: dockOf(n), el: sub(n, i) }))}
				/>
			);
		case "array":
			return (
				<div
					className={`flex ${node.orientation === "horizontal" ? "flex-row" : "flex-col"} ${grows(node, ui.layouts) ? "min-h-0 min-w-0 flex-1" : ""}`}
					style={style}
					data-node={type}
				>
					{kids.map(sub)}
				</div>
			);
		case "group":
			return (
				<Group
					node={node}
					style={style}
					shadow={shadow}
					grow={grows(node, ui.layouts)}
				>
					{kids.map(sub)}
				</Group>
			);
		case "tabbed":
			return <Tabbed node={node} style={style} at={at} sub={sub} />;
		case "canvas": {
			const width = int(node.width, -1);
			const height = int(node.height, -1);
			return (
				<div
					className="relative shrink-0"
					style={{
						...style,
						...(width > 0 && { width }),
						...(height > 0 && { height }),
					}}
					data-node={type}
				>
					{kids.map((n, i) => (
						<div
							// biome-ignore lint/suspicious/noArrayIndexKey: layout children never reorder
							key={i}
							className="absolute"
							style={{
								left: int(n.canvas_left, int(n.left, 0)),
								top: int(n.canvas_top, int(n.top, 0)),
							}}
						>
							{/* A canvas forces its children's margin to 0. */}
							{sub({ ...n, margin: 0 }, i)}
						</div>
					))}
				</div>
			);
		}
		case "item": {
			// `item_size`, else `max_*`, unless `width` and `height` are both set.
			let [w, h] = itemSize(node);
			const mw = int(node.max_width, -1);
			const mh = int(node.max_height, -1);
			if (mw > 0 && w < 1) w = mw;
			if (mh > 0 && h < 1) h = mh;
			const lw = int(node.width, -1);
			const lh = int(node.height, -1);
			if (lw > 0 && lh > 0) [w, h] = [lw, lh];
			return (
				<ItemLeaf
					code={iconOf(node)}
					width={w}
					height={h}
					align={[hAlign(node.item_h_alignment), vAlign(node.item_v_alignment)]}
					style={{ ...style, ...maxSize(node) }}
				/>
			);
		}
		case "itemgrid": {
			let [w, h] = itemSize(node);
			if (w === -1 && h === -1) [w, h] = [32, 32];
			if (w < 1 || h < 1) {
				warnOnce(
					`item_size:${w},${h}`,
					`item_size ${w}, ${h} in itemgrid not implemented`,
				);
				[w, h] = [32, 32];
			}
			const [sx, sy] = size(node.item_margin, [5, 5]);
			const rows = (Array.isArray(node.rows) ? node.rows : []).map((r) =>
				Array.isArray(r) ? r.map(str) : [],
			);
			const cols = Math.max(0, ...rows.map((r) => r.length));
			const align = [
				hAlign(node.item_h_alignment),
				vAlign(node.item_v_alignment),
			] as const;
			// Short rows: centred unless `h_alignment` is left or right.
			const justify =
				node.h_alignment === "left"
					? "flex-start"
					: node.h_alignment === "right"
						? "flex-end"
						: "center";
			return (
				<div
					className="flex shrink-0 flex-col"
					style={{ ...style, width: cols * (w + 2 * sx) }}
					data-node={type}
				>
					{rows.map((row, y) => (
						<div
							// biome-ignore lint/suspicious/noArrayIndexKey: rows never reorder
							key={y}
							className="flex"
							style={{ height: h + 2 * sy, justifyContent: justify }}
						>
							{row.map((code, x) => (
								<ItemLeaf
									// biome-ignore lint/suspicious/noArrayIndexKey: an item code may repeat
									key={x}
									code={code}
									width={w}
									height={h}
									align={[...align]}
									style={{ margin: `${sy}px ${sx}px` }}
								/>
							))}
						</div>
					))}
				</div>
			);
		}
		case "map":
			return <MapLeaf node={node} style={style} slot={at.path} />;
		default:
			// recentpins, text and anything newer: not rendered (plan "Deliberately out").
			warnOnce(
				`type:${type}`,
				`Unsupported layout node type "${type}", not rendered`,
			);
			return null;
	}
}

type Dir = "left" | "right" | "top" | "bottom" | null;
/** `to_direction`: up and down are top and bottom. */
function dockOf(n: Node): Dir {
	const d = str(n.dock);
	if (d === "left" || d === "right") return d;
	if (d === "top" || d === "up") return "top";
	if (d === "bottom" || d === "down") return "bottom";
	return null;
}

/** `Dock::relayout` as nested flex boxes: each docked child in order takes its natural size at
 * its edge, and the last one fills the rest unless there are floaters (no `dock`), which share
 * the rest side by side when only left/right docks exist, else stacked. */
function Dock({
	items,
	style,
}: {
	items: { dock: Dir; el: ReactNode }[];
	style: CSSProperties;
}) {
	const docked = items.filter((x) => x.dock);
	const floaters = items.filter((x) => !x.dock);
	const horizontal = docked.some(
		(x) => x.dock === "left" || x.dock === "right",
	);
	const vertical = docked.some((x) => x.dock === "top" || x.dock === "bottom");
	const FLEX = {
		left: "flex-row",
		right: "flex-row-reverse",
		top: "flex-col",
		bottom: "flex-col-reverse",
	};
	function nest(i: number): ReactNode {
		if (i === docked.length)
			return floaters.length ? (
				<div
					className={`flex min-h-0 min-w-0 flex-1 ${horizontal && !vertical ? "flex-row" : "flex-col"}`}
				>
					{floaters.map((f, j) => (
						// biome-ignore lint/suspicious/noArrayIndexKey: layout children never reorder
						<div key={j} className={GROW}>
							{f.el}
						</div>
					))}
				</div>
			) : null;
		const d = docked[i];
		if (i === docked.length - 1 && !floaters.length)
			return <div className={GROW}>{d.el}</div>;
		return (
			<div className={`flex min-h-0 min-w-0 flex-1 ${FLEX[d.dock ?? "top"]}`}>
				<div className="flex shrink-0 flex-col">{d.el}</div>
				{nest(i + 1)}
			</div>
		);
	}
	return (
		<div className={GROW} style={style} data-node="dock">
			{nest(0)}
		</div>
	);
}

/** `Ui::Group`: a 24 px #212121 title bar over the content, padding and spacing 4, on a
 * translucent black unless the pack gives a background. */
function Group({
	node,
	style,
	shadow,
	grow,
	children,
}: {
	node: Node;
	style: CSSProperties;
	shadow: boolean;
	grow: boolean;
	children: ReactNode;
}) {
	const header = str(node.header) || str(node.title);
	return (
		<section
			className={`flex flex-col gap-1 p-1 ${grow ? "min-h-0 min-w-0 flex-1" : ""}`}
			style={{
				...style,
				backgroundColor:
					style.backgroundColor ??
					(shadow ? "rgba(0, 0, 0, 0.498)" : "rgba(0, 0, 0, 0.29)"),
			}}
			aria-label={header || undefined}
			data-node="group"
		>
			<h3 className="flex h-6 items-center bg-[#212121] px-[11px] text-xs font-bold">
				{header}
			</h3>
			{children}
		</section>
	);
}

/** A tab's name, as `LayoutNode::getHeader` reads it (layoutnode.cpp:32). */
const tabName = (t: Node) => str(t.header) || str(t.title);

/** A tab's `icon`, a pack image path (`Tabs::setTabIcon`); `item` wins, the same field. */
const iconOf = (t: Node) => (typeof t.item === "string" ? t.item : str(t.icon));

/** `Ui::Tabs`, as the ARIA tabs pattern (arrow keys move and activate). Only the active tab is
 * mounted, the lazy-tabs mitigation. */
function Tabbed({
	node,
	style,
	at,
	sub,
}: {
	node: Node;
	style: CSSProperties;
	at: At;
	sub: (n: Node, i: number) => ReactNode;
}) {
	const { tabs: store, img, state, hinted } = useLayout();
	const ids = useId();
	const tabs = (Array.isArray(node.tabs) ? node.tabs : []).filter(isNode);
	const [saved, setSaved] = useState(() => store.get(at.path) ?? 0);
	const active = Math.min(saved, Math.max(0, tabs.length - 1));
	if (!tabs.length) warnOnce("tabbed:empty", "tabbed widget with 0 tabs");
	function pick(i: number) {
		store.set(at.path, i);
		setSaved(i);
	}
	// trackerview.cpp:795-801: `ActivateTab` picks the first tab of that name, `reset` the first.
	const names = tabs.map(tabName).join("\0");
	useLayoutEffect(() => {
		const key = `tab:${at.path}`;
		const last = hinted.get(key) ?? 0;
		let next: number | undefined;
		for (const h of state.hints) {
			if (h.seq <= last) continue;
			const i = names.split("\0").indexOf(h.value);
			if (h.name === "ActivateTab" && i >= 0) next = i;
			else if (h.name === "reset" && names) next = 0;
		}
		hinted.set(key, Math.max(last, state.hints.at(-1)?.seq ?? 0));
		if (next !== undefined) {
			store.set(at.path, next);
			setSaved(next);
		}
	}, [state.hints, hinted, store, at.path, names]);
	function onKey(e: KeyboardEvent) {
		const n = tabs.length;
		const next =
			e.key === "ArrowRight"
				? (active + 1) % n
				: e.key === "ArrowLeft"
					? (active + n - 1) % n
					: e.key === "Home"
						? 0
						: e.key === "End"
							? n - 1
							: null;
		if (next === null) return;
		e.preventDefault();
		pick(next);
		document.getElementById(`${ids}-tab-${next}`)?.focus();
	}
	const tab = tabs[active];
	return (
		<div className={GROW} style={style} data-node="tabbed">
			<div role="tablist" className="flex flex-wrap gap-px">
				{tabs.map((t, i) => (
					<button
						// biome-ignore lint/suspicious/noArrayIndexKey: tabs never reorder
						key={i}
						type="button"
						role="tab"
						id={`${ids}-tab-${i}`}
						aria-selected={i === active}
						aria-controls={`${ids}-panel`}
						tabIndex={i === active ? 0 : -1}
						onClick={() => pick(i)}
						onKeyDown={onKey}
						className={`flex items-center gap-1 px-3 py-1 text-xs font-bold ${i === active ? "bg-neutral-600" : "bg-neutral-800 text-neutral-400 hover:text-neutral-100"}`}
					>
						{iconOf(t) && (
							<img src={img(iconOf(t))} alt="" className="h-4 w-auto" />
						)}
						{tabName(t)}
					</button>
				))}
			</div>
			{tab && (
				<div
					role="tabpanel"
					id={`${ids}-panel`}
					aria-labelledby={`${ids}-tab-${active}`}
					className={GROW}
				>
					{/* A tab is a container: PopTracker builds it with type "tab". */}
					{sub({ ...tab, type: "container" }, active)}
				</div>
			)}
		</div>
	);
}

function ItemLeaf(
	props: Pick<ItemProps, "code" | "width" | "height" | "align" | "style">,
) {
	const { ui, state, img, click } = useLayout();
	return (
		<Item
			{...props}
			item={state.items[props.code]}
			img={img}
			click={click}
			smooth={ui.smooth.items}
			disabled={ui.disabled_filter}
		/>
	);
}

/** Each map stacked in a row; no `maps` means every map. */
function MapLeaf({
	node,
	style,
	slot,
}: {
	node: Node;
	style: CSSProperties;
	slot: string;
}) {
	const { ui, state, img, maps: store, hinted, click, section } = useLayout();
	const maps = Array.isArray(node.maps)
		? node.maps.filter((x): x is string => typeof x === "string")
		: Object.keys(ui.maps);
	if (!maps.length) return null;
	return (
		<div className="flex min-h-0 min-w-0 flex-1 flex-row" style={style}>
			{maps.map((name, i) => (
				<MapView
					// biome-ignore lint/suspicious/noArrayIndexKey: a map may repeat
					key={i}
					name={name}
					store={store}
					hinted={hinted}
					slot={`${slot}/${i}`}
					ui={ui}
					state={state}
					img={img}
					click={click}
					section={section}
				/>
			))}
		</div>
	);
}
