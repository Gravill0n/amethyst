import { useRouter } from "@tanstack/react-router";
import { ChevronRight, Search } from "lucide-react";
import {
	memo,
	useDeferredValue,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import type { HintRow, SlotDetail } from "../ipc.ts";
import { fold } from "../jump.ts";
import { m } from "../paraglide/messages.js";
import { useShortcut } from "../shortcuts.ts";
import { Kbd, PressedGroup, ProgressBar } from "../ui.tsx";

const VIEWS = ["in_logic", "left", "done"] as const;
export type View = (typeof VIEWS)[number];
export type SlotSearch = {
	view?: View;
	/** What the checks are filtered by. */
	filter?: string;
	/** Every item received is listed. */
	items?: "all";
	/** An item: the hint form opens filled in with it. It leaves the address at once. */
	hint?: string;
};

const text = (v: unknown) => (typeof v === "string" && v ? v : undefined);

/** What the game page shows: in the address, so that going back finds the same list, and the scroll
 * position in it. An unknown one is set to undefined: left out, the router would pass it on as it is. */
export const validateSlotSearch = ({
	view,
	filter,
	items,
	hint,
}: Record<string, unknown>): SlotSearch => ({
	view: VIEWS.find((v) => v === view),
	filter: text(filter),
	items: items === "all" ? items : undefined,
	hint: text(hint),
});

/** `in_logic` is null without a ready logic, and absent once done. */
type Check = SlotDetail["done"][number] & { in_logic?: boolean | null };
type Checks = Pick<SlotDetail, "missing" | "done">;
type Group = {
	/** Null for the checks without a region. */
	region: string | null;
	/** Counts of the whole region, whatever the view and the filter. */
	done: number;
	inLogic: number;
	left: number;
	/** The checks that the view and the filter keep. */
	checks: Check[];
};

const byName = new Intl.Collator(undefined, { numeric: true });

/** The checks by region, sorted by region with the checks without one last. `filter` keeps those
 * with it in their name or their region's. Every region is in the result, also with no check kept. */
export function groupChecks(
	{ missing, done }: Checks,
	view: View,
	filter: string,
): Group[] {
	const query = fold(filter.trim());
	const groups = new Map<string | null, Group & { all: boolean }>();
	function add(c: Check, isDone: boolean) {
		const region = c.region || null;
		let g = groups.get(region);
		if (!g) {
			const all = fold(region ?? "").includes(query);
			g = { region, done: 0, inLogic: 0, left: 0, checks: [], all };
			groups.set(region, g);
		}
		if (isDone) g.done++;
		else g.left++;
		if (c.in_logic) g.inLogic++;
		if (view === "in_logic" ? !c.in_logic : isDone !== (view === "done"))
			return;
		if (g.all || fold(c.name).includes(query)) g.checks.push(c);
	}
	for (const c of missing) add(c, false);
	for (const c of done) add(c, true);
	return [...groups.values()].sort((a, b) =>
		a.region === null
			? 1
			: b.region === null
				? -1
				: byName.compare(a.region, b.region),
	);
}

/** The hints not found yet in `slot`'s world, by location. By name, as hints carry no ids: both names
 * come from the same list of the game's locations, where each is unique. */
export const neededHere = (hints: HintRow[], slot: string) =>
	new Map(
		hints
			.filter((h) => h.finding === slot && !h.found)
			.map((h) => [h.location, h]),
	);
type Needed = ReturnType<typeof neededHere>;

function CheckList(props: {
	checks: Check[];
	needed: Needed;
	onHint: (check: string) => void;
	inRegion?: boolean;
}) {
	return (
		<ul className={props.inRegion ? "pb-2" : "divide-y divide-raised"}>
			{props.checks.map((c) => {
				// A done check is found, even if its hint doesn't say so yet.
				const hint = c.in_logic !== undefined && props.needed.get(c.name);
				return (
					<li
						key={c.id}
						className={`flex min-h-10 items-center gap-3 py-1 pr-2 ${props.inRegion ? "pl-8.5" : "pl-2"}`}
					>
						{typeof c.in_logic === "boolean" && (
							<span
								className={`h-3.5 w-2.25 shrink-0 -skew-x-24 ${c.in_logic ? "bg-ok" : "bg-raised"}`}
							>
								<span className="sr-only">
									{c.in_logic ? m.slot_in_logic() : m.slot_out_of_logic()}
								</span>
							</span>
						)}
						<span className="min-w-0 flex-1 wrap-anywhere">
							{c.name}
							{hint && (
								<span className="block text-[13px] leading-4 text-other">
									{m.slot_hinted({ player: hint.receiving, item: hint.item })}
								</span>
							)}
						</span>
						{c.in_logic !== undefined && !hint && (
							<button
								type="button"
								aria-label={m.hints_request_for({ name: c.name })}
								onClick={() => props.onHint(c.name)}
								className="bulb -my-1 size-10 shrink-0 rounded-lg hover:bg-raised tight:-mx-2"
							/>
						)}
					</li>
				);
			})}
		</ul>
	);
}

/** What each view counts in a region, and its word after the count. */
const COUNT = { in_logic: "inLogic", left: "left", done: "done" } as const;
const WORD: Record<View, (p: { count: number }) => string> = {
	in_logic: () => m.slot_legend_in_logic(),
	left: m.slot_legend_left,
	done: m.slot_legend_done,
};

/** A region and, when open, its checks. Stays mounted while it has none to show, for `started`. */
function Region(props: {
	group: Group;
	view: View;
	needed: Needed;
	onHint: (check: string) => void;
	/** Your last click on it, if any. */
	toggled: boolean | undefined;
	filtering: boolean;
	onToggle: (open: boolean) => void;
}) {
	const { group, view, toggled } = props;
	const id = useId();
	// Set once: a region doesn't open or close by itself when its count changes.
	const [started] = useState(view === "in_logic" || group.inLogic > 0);
	if (group.checks.length === 0) return null;
	const open = toggled ?? (props.filtering || started);
	const count = group[COUNT[view]];
	return (
		<details open={open} aria-labelledby={id}>
			{/* biome-ignore lint/a11y/noStaticElementInteractions: a summary is interactive, and Enter and Space click it */}
			<summary
				className="flex min-h-11.5 cursor-pointer list-none flex-wrap items-center gap-x-2.5 gap-y-1.5 rounded px-2 py-1.5 hover:bg-raised/40"
				// Not the late `toggle` event: a filter typed at once could lose it.
				onClick={(e) => {
					e.preventDefault();
					props.onToggle(!open);
				}}
			>
				<ChevronRight
					aria-hidden
					size={16}
					className={`shrink-0 text-dim ${open ? "rotate-90" : ""}`}
				/>
				<h3
					id={id}
					className="min-w-0 flex-1 font-sans font-semibold wrap-anywhere"
				>
					{group.region ?? m.slot_region_none()}
				</h3>{" "}
				<span className="w-27.5 tight:order-last tight:w-full tight:pr-1 tight:pl-6.5">
					<ProgressBar
						height="h-1.5"
						done={group.done}
						inLogic={group.inLogic}
						total={group.done + group.left}
					/>
				</span>{" "}
				<span
					className={`min-w-21.5 text-right text-sm whitespace-nowrap tabular-nums tight:min-w-0 ${view === "in_logic" ? "text-ok" : "text-dim"}`}
				>
					{count} {WORD[view]({ count })}
				</span>
			</summary>
			{open && (
				<CheckList
					checks={group.checks}
					needed={props.needed}
					onHint={props.onHint}
					inRegion
				/>
			)}
		</details>
	);
}

const EMPTY: Record<View, () => string> = {
	in_logic: m.slot_empty_in_logic,
	left: m.slot_empty_left,
	done: m.slot_empty_done,
};

/** What the view and the filter keep, by region when the logic gives them. */
const Shown = memo(function Shown(props: {
	slot: SlotDetail;
	view: View;
	filter: string;
	needed: Needed;
	onHint: (check: string) => void;
}) {
	const { slot, view, needed, onHint } = props;
	// Regions you opened or closed. Kept per view and filter, so going back to one brings back what
	// was open.
	const [toggled, setToggled] = useState<Record<string, boolean>>({});
	const query = props.filter.trim();
	const groups = groupChecks(slot, view, query);
	const shown = groups.reduce((n, g) => n + g.checks.length, 0);
	const total = groups.reduce((n, g) => n + g[COUNT[view]], 0);

	return (
		<>
			{/* Always there, so that it is announced; takes no room while empty. */}
			<p role="status" className="px-2 text-dim empty:absolute">
				{total === 0
					? EMPTY[view]()
					: query &&
						(shown
							? m.slot_filter_count({ shown, total })
							: m.slot_filter_empty())}
			</p>
			{groups.every((g) => g.region === null) ? (
				<CheckList
					checks={groups[0]?.checks ?? []}
					needed={needed}
					onHint={onHint}
				/>
			) : (
				<div className="divide-y divide-raised">
					{groups.map((g) => {
						const key = `${view}\n${query}\n${g.region ?? ""}`;
						return (
							<Region
								key={`${view}\n${g.region ?? ""}`}
								group={g}
								view={view}
								needed={needed}
								onHint={onHint}
								toggled={toggled[key]}
								filtering={query !== ""}
								onToggle={(open) => setToggled((t) => ({ ...t, [key]: open }))}
							/>
						);
					})}
				</div>
			)}
		</>
	);
});

/** Keeps the focus in `box` when an update removes what had it, or what an open dialog will give it
 * back to: what took its place gets it. Give the result to `box`. */
function useKeptFocus(box: React.RefObject<HTMLElement | null>) {
	const focused = useRef<{ el: Element; at: number } | null>(null);
	const places = () => [
		...(box.current?.querySelectorAll<HTMLElement>("button, input, summary") ??
			[]),
	];
	useLayoutEffect(() => {
		const f = focused.current;
		if (!f) return;
		const all = places();
		if (f.el.isConnected) f.at = all.indexOf(f.el as HTMLElement);
		else all[Math.min(f.at, all.length - 1)]?.focus({ preventScroll: true });
	});
	return {
		onFocus: (e: React.FocusEvent) => {
			const el = e.target as HTMLElement;
			focused.current = { el, at: places().indexOf(el) };
		},
		// Not told of what React removes. When the window loses the focus, its element keeps its own.
		onBlur: (e: React.FocusEvent) => {
			if (
				document.activeElement !== e.target &&
				!document.querySelector("dialog[open]")
			)
				focused.current = null;
		},
	};
}

/** The slot's checks: in logic, left or done, by region, with a filter. */
export function SlotChecks(props: {
	slot: SlotDetail;
	/** The room's. */
	hints: HintRow[];
	/** The view you chose. Until then, what is in logic as soon as that is known. */
	chosen: View | undefined;
	onChoose: (view: View) => void;
	/** The address's filter; what you type gets there once you leave the field. */
	filter: string;
	onFilter: (filter: string) => void;
	/** Asks for a hint about a check, by name. Always the same function: the list is drawn again for
	 * another. */
	onHint: (check: string) => void;
}) {
	const { slot, hints, chosen } = props;
	const id = useId();
	const section = useRef<HTMLElement>(null);
	const input = useRef<HTMLInputElement>(null);
	const { history } = useRouter();
	const [path] = useState(history.location.pathname);
	// What you type gets to the address when you leave the field, not at each letter: a change of
	// address reads the slot again, and WebKit allows only so many of them.
	const [filter, setFilter] = useState(props.filter);
	const [saved, setSaved] = useState(props.filter);
	if (saved !== props.filter) {
		setSaved(props.filter);
		setFilter(props.filter);
	}
	// One letter can open thousands of rows: the field shows it first, then the list follows.
	const deferred = useDeferredValue(filter);
	// Every update of the room brings new objects. By content, the list isn't drawn twice for one:
	// it follows with the slot's data.
	const now = JSON.stringify([...neededHere(hints, slot.name)]);
	const needed: Needed = useMemo(() => new Map(JSON.parse(now)), [now]);
	const keepFocus = useKeptFocus(section);
	useShortcut("filter", () => input.current?.focus());

	const ready = slot.logic.kind === "Ready";
	const view =
		chosen && (ready || chosen !== "in_logic")
			? chosen
			: ready
				? "in_logic"
				: "left";
	const views: [View, string][] = [
		["left", m.slot_view_left()],
		["done", m.slot_view_done()],
	];
	if (ready) views.unshift(["in_logic", m.slot_in_logic()]);

	return (
		<section
			ref={section}
			aria-labelledby={id}
			className="space-y-2.5"
			{...keepFocus}
		>
			<h2 id={id} className="sr-only">
				{m.slot_checks_heading()}
			</h2>
			<div className="flex flex-wrap gap-2">
				<PressedGroup
					label={m.slot_view_label()}
					options={views}
					value={view}
					onChange={props.onChoose}
				/>
				<label className="flex min-h-10 min-w-0 flex-1 basis-64 items-center gap-2.5 rounded-lg border border-line bg-deep px-2.5 text-dim outline-offset-2 outline-accent has-focus-visible:outline-2 tight:basis-full tight:gap-1.5 tight:px-2">
					<Search aria-hidden size={16} className="shrink-0" />
					<input
						ref={input}
						type="search"
						autoComplete="off"
						aria-label={m.slot_filter_label()}
						placeholder={m.slot_filter_label()}
						className="min-w-0 flex-1 bg-transparent text-ink outline-none"
						value={filter}
						onChange={(e) => setFilter(e.target.value)}
						onBlur={() => {
							// Not when the focus goes because another page is opening.
							if (filter !== saved && history.location.pathname === path)
								props.onFilter(filter);
						}}
					/>
					<Kbd id="filter" />
				</label>
			</div>
			<Shown
				slot={slot}
				view={view}
				filter={deferred}
				needed={needed}
				onHint={props.onHint}
			/>
		</section>
	);
}
