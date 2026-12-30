import { getRouteApi, Link, useRouter } from "@tanstack/react-router";
import {
	memo,
	useDeferredValue,
	useEffect,
	useId,
	useRef,
	useState,
} from "react";
import { getSlot, onOverview, type SlotDetail, setSlotMuted } from "../ipc.ts";
import { WHY_TEXT } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { loadOverview } from "./room.tsx";

const route = getRouteApi("/room/$id/slot/$slot");

/** Opens room `id` (activating it if needed), then reads its slot; null if not one of yours. */
export async function loadSlot(
	id: string,
	slot: string,
): Promise<SlotDetail | null> {
	await loadOverview(id);
	return getSlot(slot);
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

const badge = "rounded px-1.5 py-0.5 text-xs";

/** Whether the goal is in logic, or why nothing is. */
function Logic({ logic }: { logic: SlotDetail["logic"] }) {
	switch (logic.kind) {
		case "Loading":
			return (
				<p className="text-sm text-neutral-500">{m.slot_logic_loading()}</p>
			);
		case "Ready":
			return (
				<p className="text-sm">
					{logic.detail.goal
						? m.slot_goal_in_logic()
						: m.slot_goal_out_of_logic()}
				</p>
			);
		case "Unavailable":
			return (
				<p className="text-sm">
					<span className={`${badge} mr-1 bg-slate-100 text-slate-800`}>
						{m.overview_logic_none()}
					</span>{" "}
					{WHY_TEXT[logic.detail.why]()}
				</p>
			);
	}
}

/** The slot's mute. */
function Notifications({ slot }: { slot: SlotDetail }) {
	const router = useRouter();
	const ids = useId();
	// Your last click wins over the slot's data: a reload started before the save is stale.
	const [clicked, setClicked] = useState<boolean | null>(null);
	const [error, setError] = useState<string | null>(null);
	const busy = useRef(false);

	async function mute(muted: boolean) {
		if (busy.current) return;
		busy.current = true;
		setClicked(muted);
		setError(null);
		try {
			await setSlotMuted(slot.name, muted);
			router.invalidate();
		} catch (e) {
			setClicked(!muted);
			setError(m.slot_mute_failed({ error: String(e) }));
		} finally {
			busy.current = false;
		}
	}

	return (
		<section aria-labelledby={`${ids}-h`} className="space-y-2 text-sm">
			<h3 id={`${ids}-h`} className="text-base font-semibold">
				{m.slot_notify_heading()}
			</h3>
			<div>
				<label className="inline-flex items-center gap-2">
					<input
						type="checkbox"
						checked={clicked ?? slot.muted}
						aria-describedby={`${ids}-mute-help`}
						onChange={(e) => mute(e.target.checked)}
					/>
					{m.slot_mute()}
				</label>
				<p id={`${ids}-mute-help`} className="text-neutral-600">
					{m.slot_mute_help()}
				</p>
			</div>
			{error && (
				<p role="alert" className="text-red-700">
					{error}
				</p>
			)}
		</section>
	);
}

function CheckList({ checks }: { checks: Check[] }) {
	return (
		<ul className="divide-y divide-neutral-200 text-sm">
			{checks.map((c) => (
				<li key={c.id} className="flex items-center justify-between gap-2 py-1">
					<span className="wrap-anywhere">{c.name}</span>
					{c.in_logic !== null && (
						<span
							className={`${badge} shrink-0 ${c.in_logic ? "bg-emerald-100 text-emerald-800" : "bg-neutral-100 text-neutral-700"}`}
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
				<h4 id={id} className="inline font-medium wrap-anywhere">
					{group.region ?? m.slot_region_none()}
				</h4>{" "}
				<span className="ml-1 whitespace-nowrap text-neutral-600 tabular-nums">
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
			<p role="status" className="my-1 text-sm text-neutral-600">
				{query &&
					(shown
						? m.slot_filter_count({ shown, total: missing.length })
						: m.slot_filter_empty())}
			</p>
			{groups.every((g) => g.region === null) ? (
				<CheckList checks={groups[0].checks} />
			) : (
				<div className="divide-y divide-neutral-200">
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
			<h3 id={`${ids}-h`} className="mb-2 font-semibold">
				{m.slot_missing_heading()}
			</h3>
			{missing.length === 0 ? (
				<p className="text-sm text-neutral-500">{m.slot_missing_empty()}</p>
			) : (
				<>
					<label htmlFor={`${ids}-filter`} className="mb-1 block text-sm">
						{m.slot_filter_label()}
					</label>
					<input
						id={`${ids}-filter`}
						type="search"
						autoComplete="off"
						className="w-72 max-w-full rounded border border-neutral-300 px-2 py-1.5 text-sm"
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
	const loaded = route.useLoaderData();
	const [live, setLive] = useState({ after: loaded, detail: loaded });
	// What was read since the loader ran; newer loader data (or another slot's) replaces it.
	const s = live.after === loaded ? live.detail : loaded;

	// Items, locations and logic change with the room: read the slot again on every overview event.
	// Not with `router.invalidate`, which scrolls to the top. A failed read keeps what is shown.
	useEffect(() => {
		const unlisten = onOverview((o) => {
			if (o.room_id !== id) return;
			getSlot(slot).then(
				(detail) => setLive({ after: loaded, detail }),
				() => {},
			);
		});
		return () => {
			unlisten.then((f) => f());
		};
	}, [id, slot, loaded]);

	const back = (
		<Link to="/room/$id" params={{ id }} className="text-sm underline">
			{m.slot_back()}
		</Link>
	);

	if (!s)
		return (
			<main className="mx-auto max-w-screen-lg space-y-4 p-4">
				{back}
				<p
					role="alert"
					className="rounded border border-amber-300 bg-amber-50 p-3 text-sm"
				>
					{m.slot_not_found()}
				</p>
			</main>
		);

	return (
		<main className="mx-auto max-w-screen-lg space-y-6 p-4">
			<div className="space-y-1">
				{back}
				<h2 className="text-xl font-semibold break-words">{s.name}</h2>
				<p className="text-sm text-neutral-600">{s.game}</p>
				<Logic logic={s.logic} />
			</div>

			<Notifications key={s.name} slot={s} />

			<div className="grid gap-6 min-[800px]:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
				<section aria-labelledby="slot-items">
					<h3 id="slot-items" className="mb-2 font-semibold">
						{m.slot_items_heading()}
					</h3>
					{s.items.length === 0 ? (
						<p className="text-sm text-neutral-500">{m.slot_items_empty()}</p>
					) : (
						<ul className="divide-y divide-neutral-200 text-sm">
							{s.items.map((it) => (
								<li key={it.name} className="flex justify-between gap-2 py-1">
									<span className="break-words">{it.name}</span>
									<span className="tabular-nums text-neutral-600">
										×{it.count}
									</span>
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
