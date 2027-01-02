import { getRouteApi, useRouter } from "@tanstack/react-router";
import { Bell, BellOff, Lightbulb, Lock } from "lucide-react";
import {
	type ReactNode,
	useCallback,
	useEffect,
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
import { isLocked, isSlotLock, keptBy } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { PageHeader, ProgressBar } from "../ui.tsx";
import { hintTables } from "./hints.tsx";
import { ANYTHING, type Asked, RequestHintDialog } from "./request-hint.tsx";
import { NotConnected, Trouble, Unlock, useNow } from "./room.tsx";
import { Alert, primary, secondary } from "./room-form.tsx";
import {
	SlotChecks,
	type SlotSearch,
	TABS,
	type Tab,
	type Toggled,
} from "./slot-checks.tsx";
import { SlotHints } from "./slot-hints.tsx";
import { SlotItems } from "./slot-items.tsx";
import { SlotLocks } from "./slot-locks.tsx";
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

const page = "max-w-5xl space-y-4.5 p-4 leading-5.5";

/** Mutes the slot; goes in the page's header, beside `children`, with its error on a line of its own. */
function Mute({ slot, children }: { slot: SlotDetail; children: ReactNode }) {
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
			<div className="flex flex-wrap gap-2">
				{children}
				<button
					type="button"
					aria-pressed={muted}
					onClick={toggle}
					className={`${secondary} aria-pressed:border-accent aria-pressed:bg-raised`}
				>
					<Icon aria-hidden size={18} className="shrink-0" />
					{m.slot_mute()}
				</button>
			</div>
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
function Progress({ slot, locked }: { slot: SlotDetail; locked: boolean }) {
	const done = slot.done.length;
	const left = slot.missing.length;
	const inLogic =
		slot.logic.kind === "Ready" && !locked ? slot.logic.detail.in_logic : null;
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

const TAB: Record<Tab, () => string> = {
	checks: m.slot_checks_heading,
	items: m.slot_items_heading,
	hints: m.hints_heading,
};

/** The page's sections, each with how many it has. */
function Tabs(props: {
	tab: Tab;
	/** What the checks' tab is called. */
	checks: string;
	counts: Record<Tab, number | null>;
	onChange: (tab: Tab) => void;
}) {
	return (
		<nav
			aria-label={m.slot_tabs()}
			className="flex flex-wrap gap-x-1 border-b border-line"
		>
			{TABS.map((tab) => (
				<button
					key={tab}
					type="button"
					aria-current={tab === props.tab ? "true" : undefined}
					onClick={() => props.onChange(tab)}
					className="-mb-px flex min-h-11 items-center gap-2 rounded-t border-b-3 border-transparent px-4 text-[17px] text-dim -outline-offset-2 hover:bg-raised/40 hover:text-ink aria-[current]:border-accent aria-[current]:text-ink"
				>
					{tab === "checks" ? props.checks : TAB[tab]()}{" "}
					{props.counts[tab] !== null && (
						<span className="text-sm text-dim tabular-nums">
							{props.counts[tab]}
						</span>
					)}
				</button>
			))}
		</nav>
	);
}

export function SlotPage() {
	const { id, slot } = route.useParams();
	const { tab = "checks", ...search } = route.useSearch();
	const { hint } = search;
	const navigate = route.useNavigate();
	/** Changes what the page shows, without an entry of its own in the history. */
	const show = useCallback(
		(changed: SlotSearch) =>
			navigate({
				search: ({ hint: _, ...kept }) => ({ ...kept, ...changed }),
				replace: true,
				resetScroll: false,
			}),
		[navigate],
	);
	const overview = useOverview(id);
	const connected = overview !== null;
	const loaded = route.useLoaderData();
	const [live, setLive] = useState({ after: loaded, detail: loaded });
	// What was read since the loader ran; newer loader data (or another slot's) replaces it.
	const s = live.after === loaded ? live.detail : loaded;

	/** What to request a hint for; null while not asked. */
	const [asked, setAsked] = useState<Asked | null>(null);
	const askCheck = useCallback(
		(name: string) => setAsked({ kind: "Location", name }),
		[],
	);
	// Out of the address at once: closed, the form doesn't come back with a reload or a step back.
	useEffect(() => {
		if (!hint) return;
		setAsked({ kind: "Item", name: hint });
		show({});
	}, [hint, show]);

	// Here and not in the list of checks, which another tab takes away.
	const [toggled, setToggled] = useState<Toggled>({});
	const toggle = useCallback(
		(region: string, open: boolean) =>
			setToggled((t) => ({ ...t, [region]: open })),
		[],
	);

	const held = useRef(false);
	const read = useRef(() => {});

	// Items, locations and logic change with the room: read the slot again when an overview event says
	// that it changed. Not at each event: a game can have thousands of checks.
	// Not with `router.invalidate`, which scrolls to the top. A failed read keeps what is shown.
	useEffect(() => {
		if (!connected) return;
		let active = true;
		// Only the last read counts: answers can come in another order.
		let last = 0;
		let seen = "";
		read.current = () => {
			const n = ++last;
			getSlot(slot).then(
				(detail) => {
					if (active && n === last && !held.current)
						setLive({ after: loaded, detail });
				},
				// For the next event to try again.
				() => {
					seen = "";
				},
			);
		};
		const unlisten = onOverview((o) => {
			const row = o.slots.find((s) => s.name === slot);
			const now = `${o.runner} ${row?.revision}`;
			if (!active || o.room_id !== id || now === seen) return;
			seen = now;
			read.current();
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

	const row = overview.slots.find((x) => x.name === s.name);
	// Until its checks are here: the overview can say first that it connected.
	const unknown =
		s.done.length + s.missing.length === 0 &&
		!(row?.state.kind === "Connected" && row.total === 0);
	const hints = hintTables(overview.hints, [s.name], {});
	const locked = row && isLocked(row);
	const keeper = isSlotLock(s.game);
	return (
		<main className={page}>
			<PageHeader
				title={s.name}
				sub={
					<>
						{s.game}
						{row && <Connection state={row.state} />}
					</>
				}
			>
				<Mute key={s.name} slot={s}>
					<button
						type="button"
						onClick={() => setAsked(ANYTHING)}
						className={primary}
					>
						<Lightbulb aria-hidden size={18} className="shrink-0" />
						{m.hints_request_heading()}
					</button>
				</Mute>
			</PageHeader>

			{locked && (
				<div className="flex items-start gap-3 rounded-[10px] border border-line bg-panel px-4 py-3.5">
					<Lock aria-hidden size={20} className="mt-0.5 shrink-0 text-accent" />
					<div className="min-w-0 wrap-anywhere">
						<p>
							<strong>{m.lock_locked()}.</strong>{" "}
							<Unlock o={overview} s={row} />
						</p>
						{s.logic.kind === "Ready" && (
							<p className="text-dim">{m.lock_checks()}</p>
						)}
					</div>
				</div>
			)}
			{!keeper && (
				<div className="flex flex-wrap items-center gap-x-6 gap-y-3.5">
					{!unknown && <Progress slot={s} locked={!!locked} />}
					{/* It would say that the goal is in logic. */}
					{!(locked && s.logic.kind === "Ready") && (
						<Logic key={s.name} slot={s} unknown={unknown} hold={hold} />
					)}
				</div>
			)}

			<Tabs
				tab={tab}
				checks={keeper ? m.lock_games() : TAB.checks()}
				counts={{
					checks: unknown
						? null
						: keeper
							? keptBy(overview, s.name).length
							: s.missing.length + s.done.length,
					items: unknown ? null : s.items.reduce((n, it) => n + it.count, 0),
					hints: hints.need.length + hints.others.length,
				}}
				onChange={(t) => show({ tab: t === "checks" ? undefined : t })}
			/>
			{tab === "checks" && keeper && (
				<section aria-label={m.lock_games()} className="space-y-3">
					<SlotLocks slot={s} unknown={unknown} overview={overview} />
				</section>
			)}
			{tab === "checks" && !keeper && (
				<SlotChecks
					key={s.name}
					slot={s}
					unknown={unknown}
					hints={overview.hints}
					chosen={search.view}
					onChoose={(view) => show({ view })}
					filter={search.filter ?? ""}
					onFilter={(filter) => show({ filter })}
					onHint={askCheck}
					toggled={toggled}
					onToggle={toggle}
				/>
			)}
			{tab === "items" && (
				<section aria-label={TAB.items()} className="space-y-3">
					<SlotItems
						key={s.name}
						slot={s}
						unknown={unknown}
						kind={search.kind}
						onKind={(kind) => show({ kind })}
						filter={search.item ?? ""}
						onFilter={(item) => show({ item })}
					/>
				</section>
			)}
			{tab === "hints" && (
				<section aria-label={TAB.hints()} className="space-y-3">
					<SlotHints
						key={s.name}
						name={s.name}
						unknown={unknown}
						overview={overview}
						state={search.state}
						onState={(state) => show({ state })}
					/>
				</section>
			)}
			{row && <RequestHintDialog slot={row} asked={asked} onAsk={setAsked} />}
		</main>
	);
}
