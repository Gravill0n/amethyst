// PopTracker 0.35.4 layout nodes (`TrackerView::addLayoutNode`, ui/trackerview.cpp:685-1124) as
// React: containers here, item and map leaves as placeholders until Tasks 17 and 18.
import {
	type CSSProperties,
	createContext,
	type KeyboardEvent,
	type ReactNode,
	useContext,
	useId,
	useState,
} from "react";
import type { PackState, PackUi } from "../ipc.ts";
import { color, int, margin, maxSize } from "./style.ts";

type Node = Record<string, unknown>;

/** What every node reads: the pack, its state, and the active tab per `tabbed` path (kept here
 * so a tab's choice survives its parent tab being unmounted). */
export type LayoutCtx = {
	ui: PackUi;
	state: PackState;
	tabs: Map<string, number>;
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
};

/** The root: layout `root` of the pack, filling the area it is given. */
export function Layout({ ctx, root }: { ctx: LayoutCtx; root: string }) {
	return (
		<Ctx.Provider value={ctx}>
			<LayoutNode
				node={{ type: "layout", key: root }}
				at={{ parent: "", path: "", depth: 0, keys: [] }}
			/>
		</Ctx.Provider>
	);
}

/** A whole block that grows in its flex parent. */
const GROW = "flex min-h-0 min-w-0 flex-1 flex-col";

function LayoutNode({ node, at }: { node: Node; at: At }): ReactNode {
	const { ui } = useLayout();
	if (at.depth > MAX_DEPTH) {
		warnOnce("depth", "Layout depth too high!");
		return null;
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
	const sub = (n: Node, i: number) => (
		<LayoutNode
			key={i}
			node={n}
			at={{
				parent: type,
				path: `${at.path}/${i}`,
				depth: at.depth + 1,
				keys: at.keys,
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
					className={`flex ${node.orientation === "horizontal" ? "flex-row" : "flex-col"}`}
					style={style}
					data-node={type}
				>
					{kids.map(sub)}
				</div>
			);
		case "group":
			return (
				<Group node={node} style={style}>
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
		case "item":
			return <ItemLeaf code={str(node.item)} style={style} />;
		case "itemgrid":
			return (
				<div className="flex flex-col" style={style} data-node={type}>
					{(Array.isArray(node.rows) ? node.rows : []).map((row, y) => (
						// biome-ignore lint/suspicious/noArrayIndexKey: rows never reorder
						<div key={y} className="flex">
							{(Array.isArray(row) ? row : []).map((code, x) => (
								<ItemLeaf
									// biome-ignore lint/suspicious/noArrayIndexKey: an item code may repeat
									key={x}
									code={str(code)}
								/>
							))}
						</div>
					))}
				</div>
			);
		case "map":
			return <MapLeaf node={node} style={style} />;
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
	children,
}: {
	node: Node;
	style: CSSProperties;
	children: ReactNode;
}) {
	const header = str(node.header) || str(node.title);
	return (
		<section
			className="flex flex-col gap-1 p-1"
			style={{
				...style,
				backgroundColor:
					style.backgroundColor ??
					(node.dropshadow === true
						? "rgba(0, 0, 0, 0.498)"
						: "rgba(0, 0, 0, 0.29)"),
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
	const { tabs: store } = useLayout();
	const ids = useId();
	const tabs = (Array.isArray(node.tabs) ? node.tabs : []).filter(isNode);
	const [saved, setSaved] = useState(() => store.get(at.path) ?? 0);
	const active = Math.min(saved, Math.max(0, tabs.length - 1));
	if (!tabs.length) warnOnce("tabbed:empty", "tabbed widget with 0 tabs");
	function pick(i: number) {
		store.set(at.path, i);
		setSaved(i);
	}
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
						className={`px-3 py-1 text-xs font-bold ${i === active ? "bg-neutral-600" : "bg-neutral-800 text-neutral-400 hover:text-neutral-100"}`}
					>
						{str(t.title) || str(t.header)}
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

/** Placeholder until Task 17. */
function ItemLeaf({ code, style }: { code: string; style?: CSSProperties }) {
	const { state } = useLayout();
	return (
		<span
			role="img"
			aria-label={state.items[code]?.name ?? code}
			data-item={code}
			className="inline-block size-8 shrink-0"
			style={style}
		/>
	);
}

/** Placeholder until Task 18; no `maps` means every map. */
function MapLeaf({ node, style }: { node: Node; style: CSSProperties }) {
	const { ui } = useLayout();
	const maps = Array.isArray(node.maps)
		? node.maps.filter((x): x is string => typeof x === "string")
		: Object.keys(ui.maps);
	if (!maps.length) return null;
	return (
		<div className="flex min-h-0 min-w-0 flex-1 flex-row" style={style}>
			{maps.map((name, i) => (
				<div
					// biome-ignore lint/suspicious/noArrayIndexKey: a map may repeat
					key={i}
					role="img"
					aria-label={name}
					data-map={name}
					className="min-h-[200px] min-w-[200px] flex-1"
				/>
			))}
		</div>
	);
}
