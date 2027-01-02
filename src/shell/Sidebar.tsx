import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { Lightbulb, List, Lock, Settings } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef } from "react";
import type { Overview, SlotLogic, SlotRow } from "../ipc.ts";
import { useOverview } from "../live.ts";
import {
	isLocked,
	isSlotLock,
	keptBy,
	logicCell,
	logicOf,
} from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { type ShortcutId, useShortcut } from "../shortcuts.ts";
import { Kbd, ProgressBar, progressText } from "../ui.tsx";

// The outline is drawn inside: the scrolling list would cut it.
const entry =
	"group flex shrink-0 rounded-lg px-3 -outline-offset-2 hover:bg-raised aria-[current=page]:bg-raised strip:h-11 strip:min-h-0 strip:flex-col strip:items-center strip:justify-center strip:gap-0.5 strip:px-1 strip:[anchor-name:--entry] strip:[anchor-scope:--entry]";
const row = `${entry} min-h-11 items-center gap-2.5`;
/** An entry's text and accessible name. In the strip it is a panel beside the entry, transparent
 * (still read) until the entry is hovered or has keyboard focus. `fixed`, so that the scrolling
 * list doesn't cut it, and anchored, so that it stays level with its entry once the list scrolled. */
const label =
	"strip:pointer-events-none strip:fixed strip:left-18 strip:[align-self:anchor-center] strip:[position-anchor:--entry] strip:z-20 strip:w-max strip:max-w-96 strip:rounded-lg strip:border strip:border-line strip:bg-panel strip:px-3 strip:py-2 strip:opacity-0 strip:group-hover:opacity-100 strip:group-focus-visible:opacity-100";
/** The label of an entry of one line: its text, then its keys. */
const line = `${label} flex flex-1 items-center justify-between gap-2.5`;
/** What the strip shows instead. */
const short = "hidden max-w-full text-xs leading-3.5 strip:block";
const icon = { "aria-hidden": true, size: 18, className: "text-accent" };
/** A link is also current on the pages under its own, unless `exact`. */
const exact = { exact: true, includeSearch: false };

/** The full sidebar, or from 1360 px down the strip: the same entries, 72 px wide. */
export function Sidebar() {
	const o = useOverview();
	const c = o && connection(o);
	const navigate = useNavigate();
	useShortcut("settings", () => navigate({ to: "/settings" }));
	return (
		<nav
			aria-label={m.sidebar_label()}
			className="flex w-62 flex-col gap-1 bg-deep px-3 py-4 leading-5.5 strip:w-18 strip:px-1 strip:py-2"
		>
			<Link
				to="/"
				activeOptions={exact}
				className={`${entry} mb-2 min-h-12 items-center gap-2.5 py-1 strip:py-0`}
			>
				<span className="relative shrink-0">
					<Crystal />
					{c && (
						<span
							aria-hidden
							className={`absolute -right-1 -bottom-0.5 hidden size-2.5 rounded-full border-2 strip:block ${c.all ? "border-ok bg-ok" : "border-warn bg-deep"}`}
						/>
					)}
				</span>
				<span className={`${label} min-w-0`}>
					<span className="block font-heading text-[17px] font-semibold wrap-anywhere">
						{o ? o.room_name : m.rooms_heading()}
					</span>
					{c && (
						<span className="block text-[13px] leading-4.25 text-dim">
							{c.text}, {m.sidebar_switch()}
						</span>
					)}
				</span>
				{c && !c.all && c.connected > 0 && (
					<span aria-hidden className={`${short} text-dim`}>
						{c.connected}/{c.total}
					</span>
				)}
			</Link>
			{o && <Room o={o} />}
			<Link to="/settings" className={`${row} mt-auto`}>
				<Settings {...icon} />
				<span className={line}>
					{m.settings_heading()} <Kbd id="settings" />
				</span>
			</Link>
		</nav>
	);
}

function Room({ o }: { o: Overview }) {
	const heading = useId();
	const list = useRef<HTMLUListElement>(null);
	const path = useLocation({ select: (l) => l.pathname });
	const params = { id: o.room_id };
	const navigate = useNavigate();
	useShortcut("overview", () => navigate({ to: "/room/$id", params }));
	useShortcut("hints", () => navigate({ to: "/room/$id/hints", params }));
	const mine = o.slots.filter((s) => s.mine);
	const names = shortNames(mine.map((s) => s.name));
	const hints = o.hints.filter((h) => !h.found).length;

	// biome-ignore lint/correctness/useExhaustiveDependencies: again on every page.
	useEffect(() => {
		list.current
			?.querySelector("[aria-current=page]")
			?.scrollIntoView({ block: "nearest" });
	}, [path]);

	return (
		<>
			<Link
				to="/room/$id"
				params={params}
				activeOptions={exact}
				className={row}
			>
				<List {...icon} />
				<span className={line}>
					{m.sidebar_overview()} <Kbd id="overview" />
				</span>
			</Link>
			<Link to="/room/$id/hints" params={params} className={row}>
				<Lightbulb {...icon} />
				<span className={line}>
					<span className="flex-1">{m.hints_heading()}</span>{" "}
					<span className="text-dim">
						{hints}
						<span className="sr-only strip:not-sr-only">
							{" "}
							{m.sidebar_hints_left()}
						</span>
					</span>{" "}
					<Kbd id="hints" />
				</span>
				<span aria-hidden className={`${short} text-dim`}>
					{hints}
				</span>
			</Link>
			{mine.length > 0 && (
				<>
					<div className="flex justify-between px-3 pt-3.5 pb-1.5 text-sm text-dim strip:sr-only">
						<h2 id={heading} className="font-sans font-normal">
							{m.sidebar_games()}
						</h2>
						<span aria-hidden>{m.overview_col_logic()}</span>
					</div>
					<ul
						ref={list}
						aria-labelledby={heading}
						data-scroll-restoration-id="shell"
						className="relative mb-2 flex min-h-0 flex-col gap-1 overflow-y-auto strip:gap-0.5 strip:[scrollbar-width:thin]"
					>
						{mine.map((s, i) => (
							<li key={s.name}>
								<Game o={o} s={s} short={names[i]} keys={`game${i + 1}`} />
							</li>
						))}
					</ul>
				</>
			)}
		</>
	);
}

function Game(props: {
	o: Overview;
	s: SlotRow;
	short: string;
	keys: ShortcutId;
}) {
	const { o, s, keys } = props;
	const logic = logicOf(s);
	const ready = logic?.kind === "Ready";
	const tone = `${ready ? "font-bold" : ""} tabular-nums ${s.stuck ? "text-warn" : ready ? "text-ok" : "text-dim"}`;
	const kept = isSlotLock(s.game) ? keptBy(o, s.name) : [];
	const open = kept.filter((g) => !isLocked(g)).length;
	const state = isLocked(s)
		? m.lock_locked()
		: kept.length > 0
			? m.lock_count({ open, total: kept.length })
			: s.stuck
				? m.overview_logic_stuck()
				: logic
					? logicCell(logic).text
					: s.state.kind === "Connected"
						? "—"
						: m.sidebar_not_connected();
	const brief: ReactNode = isLocked(s) ? (
		<Lock size={15} className="inline" />
	) : kept.length > 0 ? (
		`${open}/${kept.length}`
	) : (
		briefState(logic, state)
	);
	/** The strip's panel gives the count in words, and any state in full. */
	const full = ready && !s.stuck ? "" : state;
	const checks = {
		done: s.checked,
		inLogic: ready ? logic.detail.in_logic : null,
		total: s.total,
	};
	const to = {
		to: "/room/$id/slot/$slot",
		params: { id: o.room_id, slot: s.name },
	} as const;
	const navigate = useNavigate();
	useShortcut(keys, () => navigate(to));
	return (
		<Link
			{...to}
			className={`${entry} min-h-13 flex-col justify-center gap-1.75`}
		>
			<span className={label}>
				{/* A name that a long state would cut keeps its line: the state goes under it. */}
				<span className="flex flex-wrap items-center gap-x-2 strip:flex-nowrap">
					<span className="min-w-0 flex-auto wrap-anywhere">{s.name}</span>{" "}
					<span className="ml-auto flex items-center gap-2">
						<span
							aria-hidden={!!full && full !== brief}
							className={`${tone} ${full === brief ? "" : "strip:hidden"}`}
						>
							{brief}
						</span>
						{full && full !== brief && (
							<span className={`${tone} sr-only strip:not-sr-only`}>
								{full}
							</span>
						)}{" "}
						<Kbd id={keys} />
					</span>
				</span>
				<span className="hidden text-[13px] leading-4.25 text-dim strip:block">
					{s.game}
					{/* Read from the bar. */}
					<span aria-hidden className="block">
						{s.total > 0 && progressText(checks)}
					</span>
				</span>
			</span>
			<span aria-hidden className={`${short} truncate`}>
				{props.short}
			</span>
			<span aria-hidden className={`${short} truncate ${tone}`}>
				{brief}
			</span>
			<ProgressBar {...checks} />
		</Link>
	);
}

/** `state` in the room that a name and its keys leave. */
function briefState(logic: SlotLogic | null, state: string): string {
	if (!logic) return "—";
	if (logic.kind === "Loading") return "…";
	return logic.kind === "Unavailable" ? m.sidebar_logic_none_short() : state;
}

const SHORT = 7;

/** Your games' names for the strip: without the beginning they all share up to a separator, then 7
 * characters. Those that would look the same show their first 4 and last 2.
 * ponytail: two long names with both of those the same still look alike; the full one is on hover. */
export function shortNames(names: string[]): string[] {
	const [first = "", ...others] = names;
	const shortest = Math.min(first.length, ...others.map((n) => n.length));
	let shared = 0;
	// Not the last character: a name never ends up empty.
	for (let i = 1; i < shortest; i++) {
		if (!others.every((n) => n.startsWith(first.slice(0, i)))) break;
		if ("_- ".includes(first[i - 1])) shared = i;
	}
	const rest = names.map((n) => [...n.slice(shared)]);
	const cut = rest.map((n) => n.slice(0, SHORT).join(""));
	return cut.map((n, i) =>
		cut.indexOf(n) === cut.lastIndexOf(n)
			? n
			: [...rest[i].slice(0, 4), "…", ...rest[i].slice(-2)].join(""),
	);
}

/** How many of your games are connected, also shown on Rooms. The other players' connections don't
 * stop you from playing. */
export function connection(o: Overview) {
	const mine = o.slots.filter((s) => s.mine);
	const total = mine.length;
	const connected = mine.filter((s) => s.state.kind === "Connected").length;
	const all = total > 0 && connected === total;
	const text = all
		? m.rooms_connected()
		: total === 0
			? m.sidebar_not_connected()
			: m.sidebar_partly_connected({ connected, total });
	return { connected, total, all, text };
}

export function Crystal({ className = "h-7 w-6" }) {
	return (
		<svg
			aria-hidden="true"
			viewBox="0 0 24 28"
			className={`shrink-0 ${className}`}
		>
			<path d="M12 0L2 8v12l10 8z" className="fill-done" />
			<path d="M12 0l10 8v12l-10 8z" className="fill-accent" />
			<path d="M12 0l4 11-4 17-4-17z" className="fill-ink" />
		</svg>
	);
}
