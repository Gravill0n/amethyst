import { getRouteApi, useRouter } from "@tanstack/react-router";
import { Bell, BellOff } from "lucide-react";
import {
	memo,
	useDeferredValue,
	useEffect,
	useId,
	useRef,
	useState,
} from "react";
import {
	type ConnState,
	getSlot,
	onOverview,
	type SlotDetail,
	setSlotMuted,
} from "../ipc.ts";
import { loadOverview, useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { PageHeader, ProgressBar } from "../ui.tsx";
import { NotConnected, Trouble, useNow } from "./room.tsx";
import { Alert, secondary } from "./room-form.tsx";
import { Logic } from "./slot-logic.tsx";

const route = getRouteApi("/room/$id/slot/$slot");

/** Reads a slot of room `id`: null if not one of yours, undefined while that room isn't connected
 * (another one can have a slot of the same name). */
export async function loadSlot(
	id: string,
	slot: string,
): Promise<SlotDetail | null | undefined> {
	const o = await loadOverview();
	return o?.room_id === id ? getSlot(slot) : undefined;
}

type Check = SlotDetail["missing"][number];
type Group = {
	/** Null for the checks without a region. */
	region: string | null;
	/** Counts of the whole region, whatever the filter. */
	inLogic: number;
	left: number;
	/** The checks the filter keeps. */
	checks: Check[];
};

const byName = new Intl.Collator(undefined, { numeric: true });
/** For comparing without case and accents. */
const fold = (s: string) =>
	s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** The checks by region, sorted by region with the checks without one last. `filter` keeps those
 * with it in their name or their region's; a group it leaves empty stays in the result. */
export function groupChecks(missing: Check[], filter: string): Group[] {
	const query = fold(filter.trim());
	const groups = new Map<string | null, Group & { all: boolean }>();
	for (const c of missing) {
		const region = c.region || null;
		let g = groups.get(region);
		if (!g) {
			const all = fold(region ?? "").includes(query);
			g = { region, inLogic: 0, left: 0, checks: [], all };
			groups.set(region, g);
		}
		g.left++;
		if (c.in_logic) g.inLogic++;
		if (g.all || fold(c.name).includes(query)) g.checks.push(c);
	}
	return [...groups.values()].sort((a, b) =>
		a.region === null
			? 1
			: b.region === null
				? -1
				: byName.compare(a.region, b.region),
	);
}

const page = "max-w-5xl space-y-4.5 p-4 leading-5.5";
const badge = "rounded px-1.5 py-0.5 text-xs";

/** Mutes the slot; goes in the page's header, with its error on a line of its own. */
function Mute({ slot }: { slot: SlotDetail }) {
	const router = useRouter();
	// Your last click wins over the slot's data: a reload started before the save is stale.
	const [clicked, setClicked] = useState<boolean | null>(null);
	const [error, setError] = useState<string | null>(null);
	const busy = useRef(false);
	const muted = clicked ?? slot.muted;
	const Icon = muted ? BellOff : Bell;

	async function toggle() {
		if (busy.current) return;
		busy.current = true;
		setClicked(!muted);
		setError(null);
		try {
			await setSlotMuted(slot.name, !muted);
			router.invalidate();
		} catch (e) {
			setClicked(muted);
			setError(m.slot_mute_failed({ error: String(e) }));
		} finally {
			busy.current = false;
		}
	}

	return (
		<>
			<button
				type="button"
				aria-pressed={muted}
				onClick={toggle}
				className={`${secondary} aria-pressed:border-accent aria-pressed:bg-raised`}
			>
				<Icon aria-hidden size={18} className="shrink-0" />
				{m.slot_mute()}
			</button>
			{error && (
				<div className="basis-full wrap-anywhere">
					<Alert text={error} />
				</div>
			)}
		</>
	);
}

function Connection({ state }: { state: ConnState }) {
	return <Trouble state={state} now={useNow()} />;
}

/** The slot's checks in numbers: the bar and its legend. */
function Progress({ slot }: { slot: SlotDetail }) {
	const done = slot.done.length;
	const left = slot.missing.length;
	const inLogic =
		slot.logic.kind === "Ready" ? slot.logic.detail.in_logic : null;
	const legend: [number, string, string][] =
		inLogic === null
			? [
					[done, m.slot_legend_done({ count: done }), "bg-done"],
					[left, m.slot_legend_left({ count: left }), "bg-raised"],
				]
			: [
					[done, m.slot_legend_done({ count: done }), "bg-done"],
					[inLogic, m.slot_legend_in_logic(), "bg-ok"],
					[left - inLogic, m.slot_legend_out_of_logic(), "bg-raised"],
				];
	return (
		<>
			{/* The legend says it. */}
			<div aria-hidden className="basis-full">
				<ProgressBar
					height="h-4"
					done={done}
					inLogic={inLogic}
					total={done + left}
				/>
			</div>
			<ul className="flex flex-wrap gap-x-6 gap-y-1.5">
				{legend.map(([count, label, color]) => (
					<li key={color} className="flex items-center gap-2 text-dim">
						<span aria-hidden className={`h-3.5 w-2.25 -skew-x-24 ${color}`} />
						<strong className="text-[17px] text-ink tabular-nums">
							{count}
						</strong>{" "}
						{label}
					</li>
				))}
			</ul>
		</>
	);
}

function CheckList({ checks }: { checks: Check[] }) {
	return (
		<ul className="divide-y divide-raised text-sm">
			{checks.map((c) => (
				<li key={c.id} className="flex items-center justify-between gap-2 py-1">
					<span className="wrap-anywhere">{c.name}</span>
					{c.in_logic !== null && (
						<span
							className={`${badge} shrink-0 bg-raised ${c.in_logic ? "text-ok" : "text-dim"}`}
						>
							{c.in_logic ? m.slot_in_logic() : m.slot_out_of_logic()}
						</span>
					)}
				</li>
			))}
		</ul>
	);
}

/** A region and, when open, its checks. Stays mounted while the filter hides it, for `started`. */
function Region({
	group,
	toggled,
	filtering,
	onToggle,
}: {
	group: Group;
	/** Your last click on it, if any. */
	toggled: boolean | undefined;
	filtering: boolean;
	onToggle: (open: boolean) => void;
}) {
	const id = useId();
	// Set once: a region doesn't open or close by itself when its count changes.
	const [started] = useState(group.inLogic > 0);
	if (group.checks.length === 0) return null;
	const open = toggled ?? (filtering || started);
	return (
		<details open={open} aria-labelledby={id} className="py-1 text-sm">
			{/* biome-ignore lint/a11y/noStaticElementInteractions: a summary is interactive, and Enter and Space click it */}
			<summary
				className="cursor-pointer py-1"
				// Not the late `toggle` event: a filter typed at once could lose it.
				onClick={(e) => {
					e.preventDefault();
					onToggle(!open);
				}}
			>
				<h3 id={id} className="inline font-medium wrap-anywhere">
					{group.region ?? m.slot_region_none()}
				</h3>{" "}
				<span className="ml-1 whitespace-nowrap text-dim tabular-nums">
					{m.slot_region_counts({ in_logic: group.inLogic, left: group.left })}
				</span>
			</summary>
			{open && (
				<div className="pl-4">
					<CheckList checks={group.checks} />
				</div>
			)}
		</details>
	);
}

/** What the filter keeps, by region when the logic gives them. */
const FilteredChecks = memo(function FilteredChecks({
	missing,
	filter,
}: {
	missing: Check[];
	filter: string;
}) {
	// Regions you opened or closed. Kept per filter, so clearing it brings back what was open.
	const [toggled, setToggled] = useState<Record<string, boolean>>({});
	const groups = groupChecks(missing, filter);
	const query = filter.trim();
	const shown = groups.reduce((n, g) => n + g.checks.length, 0);

	return (
		<>
			<p role="status" className="my-1 text-sm text-dim">
				{query &&
					(shown
						? m.slot_filter_count({ shown, total: missing.length })
						: m.slot_filter_empty())}
			</p>
			{groups.every((g) => g.region === null) ? (
				<CheckList checks={groups[0].checks} />
			) : (
				<div className="divide-y divide-raised">
					{groups.map((g) => {
						const key = `${query}\n${g.region ?? ""}`;
						return (
							<Region
								key={g.region ?? ""}
								group={g}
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

function MissingChecks({ missing }: { missing: Check[] }) {
	const ids = useId();
	const [filter, setFilter] = useState("");
	// One letter can open thousands of rows: the field shows it first, then the list follows.
	const deferred = useDeferredValue(filter);

	return (
		<section aria-labelledby={`${ids}-h`}>
			<h2 id={`${ids}-h`} className="mb-2 font-semibold">
				{m.slot_missing_heading()}
			</h2>
			{missing.length === 0 ? (
				<p className="text-sm text-dim">{m.slot_missing_empty()}</p>
			) : (
				<>
					<label htmlFor={`${ids}-filter`} className="mb-1 block text-sm">
						{m.slot_filter_label()}
					</label>
					<input
						id={`${ids}-filter`}
						type="search"
						autoComplete="off"
						className="w-72 max-w-full rounded border border-line bg-deep px-2 py-1.5 text-sm"
						value={filter}
						onChange={(e) => setFilter(e.target.value)}
					/>
					<FilteredChecks missing={missing} filter={deferred} />
				</>
			)}
		</section>
	);
}

export function SlotPage() {
	const { id, slot } = route.useParams();
	const overview = useOverview(id);
	const connected = overview !== null;
	const loaded = route.useLoaderData();
	const [live, setLive] = useState({ after: loaded, detail: loaded });
	// What was read since the loader ran; newer loader data (or another slot's) replaces it.
	const s = live.after === loaded ? live.detail : loaded;

	const held = useRef(false);
	const read = useRef(() => {});

	// Items, locations and logic change with the room: read the slot again on every overview event.
	// Not with `router.invalidate`, which scrolls to the top. A failed read keeps what is shown.
	useEffect(() => {
		if (!connected) return;
		let active = true;
		// Only the last read counts: answers can come in another order.
		let last = 0;
		read.current = () => {
			const n = ++last;
			getSlot(slot).then(
				(detail) => {
					if (active && n === last && !held.current)
						setLive({ after: loaded, detail });
				},
				() => {},
			);
		};
		const unlisten = onOverview((o) => {
			if (active && o.room_id === id) read.current();
		});
		// For the events between the loader's read and now.
		unlisten.then(() => active && read.current());
		return () => {
			active = false;
			unlisten.then((f) => f());
		};
	}, [id, slot, loaded, connected]);

	function hold(on: boolean) {
		held.current = on;
		if (!on) read.current();
	}

	if (!overview) return <NotConnected id={id} />;
	// Just connected from this page: the first read is on its way.
	if (s === undefined) return null;
	if (!s)
		return (
			<main className={page}>
				<PageHeader title={slot} />
				<p role="alert" className="rounded border border-warn bg-panel p-3">
					{m.slot_not_found()}
				</p>
			</main>
		);

	const state = overview.slots.find((x) => x.name === s.name)?.state;
	return (
		<main className={page}>
			<PageHeader
				title={s.name}
				sub={
					<>
						{s.game}
						{state && <Connection state={state} />}
					</>
				}
			>
				<Mute key={s.name} slot={s} />
			</PageHeader>

			<div className="flex flex-wrap items-center gap-x-6 gap-y-3.5">
				<Progress slot={s} />
				<Logic key={s.name} slot={s} hold={hold} />
			</div>

			<div className="grid grid-cols-[minmax(0,1fr)_minmax(0,2fr)] gap-6 tight:grid-cols-1">
				<section aria-labelledby="slot-items">
					<h2 id="slot-items" className="mb-2 font-semibold">
						{m.slot_items_heading()}
					</h2>
					{s.items.length === 0 ? (
						<p className="text-sm text-dim">{m.slot_items_empty()}</p>
					) : (
						<ul className="divide-y divide-raised text-sm">
							{s.items.map((it) => (
								<li key={it.name} className="flex justify-between gap-2 py-1">
									<span className="break-words">{it.name}</span>
									<span className="tabular-nums text-dim">×{it.count}</span>
								</li>
							))}
						</ul>
					)}
				</section>

				<MissingChecks key={s.name} missing={s.missing} />
			</div>
		</main>
	);
}
