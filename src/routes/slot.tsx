import { getRouteApi, Link, useRouter } from "@tanstack/react-router";
import {
	memo,
	useDeferredValue,
	useEffect,
	useId,
	useRef,
	useState,
} from "react";
import {
	chooseSlotYaml,
	getSlot,
	type LogicWhy,
	onOverview,
	retryLogic,
	type SlotDetail,
	type SlotLogic,
	setSlotMuted,
} from "../ipc.ts";
import { loadOverview, useOverview } from "../live.ts";
import { WHY_TEXT } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { NotConnected } from "./room.tsx";
import { Alert, secondary } from "./room-form.tsx";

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

const badge = "rounded px-1.5 py-0.5 text-xs";

/** After `WHY_TEXT`: more about the reason, and what to do. */
const HELP_TEXT: Record<LogicWhy, () => string> = {
	no_archipelago: m.slot_help_no_archipelago,
	not_set_up: m.slot_help_not_set_up,
	no_tracker: m.slot_help_no_tracker,
	no_start: m.slot_help_no_start,
	timeout: m.slot_help_timeout,
	stopped: m.slot_help_stopped,
	no_apworld: m.slot_help_no_apworld,
	needs_yaml: m.slot_help_needs_yaml,
	bad_yaml: m.slot_help_bad_yaml,
	disabled: m.slot_help_disabled,
	generator: m.slot_help_generator,
	crash: m.slot_help_crash,
};
/** Instead of it for a detail that is a code, by `why:detail`. */
const CODE_TEXT: Record<string, (() => string) | undefined> = {
	"needs_yaml:several": m.slot_help_needs_yaml_several,
	"bad_yaml:wrong_name": m.slot_help_bad_yaml_wrong_name,
	"bad_yaml:wrong_game": m.slot_help_bad_yaml_wrong_game,
	"bad_yaml:unreadable": m.slot_help_bad_yaml_unreadable,
	"bad_yaml:too_large": m.slot_help_bad_yaml_too_large,
	"bad_yaml:several": m.slot_help_bad_yaml_several,
	"bad_yaml:not_saved": m.slot_help_bad_yaml_not_saved,
};
const IN_SETTINGS: LogicWhy[] = [
	"no_archipelago",
	"not_set_up",
	"no_tracker",
	"no_start",
];
const RETRIABLE: LogicWhy[] = [
	"no_start",
	"timeout",
	"stopped",
	"no_apworld",
	"needs_yaml",
	"generator",
	"crash",
];

/** The button that chooses the slot's YAML; null where another one would change nothing. */
function yamlButton({ logic, uses_yaml }: SlotDetail): string | null {
	const why = logic.kind === "Unavailable" ? logic.detail.why : null;
	if (why === "needs_yaml" || why === "bad_yaml") return m.slot_yaml_choose();
	const loads =
		logic.kind === "Ready" ||
		why === "generator" ||
		why === "timeout" ||
		why === "crash";
	return uses_yaml && loads ? m.slot_yaml_choose_another() : null;
}

/** Whether the goal is in logic, or why nothing is and what to do about it. */
function Logic({
	slot,
	hold,
}: {
	slot: SlotDetail;
	/** `true`: the slot's data stays as it is, until `false` reads it again. */
	hold: (on: boolean) => void;
}) {
	const section = useRef<HTMLElement>(null);
	// The logic you retried: loading, until newer data replaces it.
	const [retried, setRetried] = useState<SlotLogic | null>(null);
	const [error, setError] = useState<string | null>(null);
	/** From the click on the YAML button until the file is taken, refused or not chosen. */
	const [choosing, setChoosing] = useState(false);
	const [chosen, setChosen] = useState(false);
	const logic: SlotLogic =
		slot.logic === retried ? { kind: "Loading" } : slot.logic;
	const none = logic.kind === "Unavailable" ? logic.detail : null;
	const code = none && CODE_TEXT[`${none.why}:${none.detail}`];
	const yaml = yamlButton({ ...slot, logic });

	// The YAML button goes once its slot loads, and the focus with it. As for `retry`.
	useEffect(() => {
		if (chosen && !yaml && document.activeElement === document.body)
			section.current?.focus();
	}, [chosen, yaml]);

	async function chooseYaml() {
		if (choosing) return;
		setChoosing(true);
		setChosen(false);
		setError(null);
		try {
			const res = await chooseSlotYaml(slot.name);
			if (res.ok) {
				setChosen(res.value);
				if (res.value) hold(false);
			} else if (res.error.kind === "Refused") {
				const why = CODE_TEXT[`bad_yaml:${res.error.detail}`];
				const reason = (why ?? m.slot_help_bad_yaml)();
				setError(m.slot_yaml_refused({ reason }));
			} else setError(m.setup_error_unexpected());
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setChoosing(false);
		}
	}

	async function retry() {
		if (choosing) return;
		// The button is about to go. Not to the status, which would be read twice.
		section.current?.focus();
		setRetried(slot.logic);
		// The old reason, read once more, would look like the retry's result.
		hold(true);
		setChosen(false);
		setError(null);
		try {
			await retryLogic();
		} catch {
			setRetried(null);
			setError(m.setup_error_unexpected());
		} finally {
			hold(false);
		}
	}

	// Never `disabled`, which would drop the focus.
	const busy = {
		type: "button" as const,
		"aria-disabled": choosing,
		className: `${secondary} aria-disabled:opacity-50`,
	};

	return (
		<section
			ref={section}
			tabIndex={-1}
			aria-label={m.settings_logic_heading()}
			className="max-w-prose space-y-2 text-sm"
		>
			<div role="status" aria-label={m.settings_logic_heading()}>
				{logic.kind === "Loading" && (
					<p className="text-dim">{m.slot_logic_loading()}</p>
				)}
				{logic.kind === "Ready" && (
					<p>
						{slot.goal_status === 30
							? m.slot_goal_done()
							: logic.detail.goal
								? m.slot_goal_in_logic()
								: m.slot_goal_out_of_logic()}
					</p>
				)}
				{none && (
					<>
						<p>
							<span className={`${badge} mr-1 bg-raised text-ink`}>
								{m.overview_logic_none()}
							</span>{" "}
							{WHY_TEXT[none.why]()}
						</p>
						<p className="mt-1 text-dim">{(code ?? HELP_TEXT[none.why])()}</p>
					</>
				)}
				{chosen && logic.kind !== "Loading" && (
					<p className="mt-1">{m.slot_yaml_chosen()}</p>
				)}
			</div>
			{logic.kind === "Ready" && slot.options_from_yaml && (
				<p className="text-dim">{m.slot_logic_options()}</p>
			)}
			{none?.detail && !code && (
				<details>
					<summary className="cursor-pointer">{m.slot_logic_detail()}</summary>
					{/* From outside (a Python error…), cut at 1000 characters by Rust. */}
					<pre className="mt-1 rounded bg-panel p-2 text-xs whitespace-pre-wrap wrap-anywhere">
						{none.detail}
					</pre>
				</details>
			)}
			{logic.kind !== "Loading" && <Alert text={error} />}
			{/* One row for all, so that the YAML button keeps the focus when the logic changes. */}
			<div className="flex flex-wrap gap-2 empty:hidden">
				{yaml && (
					<button {...busy} onClick={chooseYaml}>
						{yaml}
					</button>
				)}
				{none && IN_SETTINGS.includes(none.why) && (
					<Link to="/settings" className={secondary}>
						{m.slot_logic_settings()}
					</Link>
				)}
				{none && RETRIABLE.includes(none.why) && (
					<button {...busy} onClick={retry}>
						{m.slot_logic_retry()}
					</button>
				)}
			</div>
		</section>
	);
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
				<p id={`${ids}-mute-help`} className="text-dim">
					{m.slot_mute_help()}
				</p>
			</div>
			{error && (
				<p role="alert" className="text-danger">
					{error}
				</p>
			)}
		</section>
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
				<h4 id={id} className="inline font-medium wrap-anywhere">
					{group.region ?? m.slot_region_none()}
				</h4>{" "}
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
			<h3 id={`${ids}-h`} className="mb-2 font-semibold">
				{m.slot_missing_heading()}
			</h3>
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
	const connected = useOverview(id) !== null;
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

	const back = (
		<Link to="/room/$id" params={{ id }} className="text-sm underline">
			{m.slot_back()}
		</Link>
	);

	if (!connected) return <NotConnected id={id} />;
	// Just connected from this page: the first read is on its way.
	if (s === undefined) return null;
	if (!s)
		return (
			<main className="mx-auto max-w-screen-lg space-y-4 p-4">
				{back}
				<p
					role="alert"
					className="rounded border border-warn bg-panel p-3 text-sm"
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
				<p className="text-sm text-dim">{s.game}</p>
				<Logic key={s.name} slot={s} hold={hold} />
			</div>

			<Notifications key={s.name} slot={s} />

			<div className="grid grid-cols-[minmax(0,1fr)_minmax(0,2fr)] gap-6 tight:grid-cols-1">
				<section aria-labelledby="slot-items">
					<h3 id="slot-items" className="mb-2 font-semibold">
						{m.slot_items_heading()}
					</h3>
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
