import { getRouteApi, useRouter } from "@tanstack/react-router";
import { Bell, BellOff, Lightbulb } from "lucide-react";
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
import { m } from "../paraglide/messages.js";
import { PageHeader, ProgressBar } from "../ui.tsx";
import { ANYTHING, type Asked, RequestHintDialog } from "./request-hint.tsx";
import { NotConnected, Trouble, useNow } from "./room.tsx";
import { Alert, primary, secondary } from "./room-form.tsx";
import { SlotChecks, type SlotSearch } from "./slot-checks.tsx";
import { Logic } from "./slot-logic.tsx";
import { SlotHints, SlotItems } from "./slot-side.tsx";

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

export function SlotPage() {
	const { id, slot } = route.useParams();
	const { view, filter, items, hint } = route.useSearch();
	const navigate = route.useNavigate();
	/** Changes what the page shows, without an entry of its own in the history. */
	const show = useCallback(
		(changed: SlotSearch) =>
			navigate({
				search: ({ view, filter, items }) => ({
					view,
					filter,
					items,
					...changed,
				}),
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

	const row = overview.slots.find((x) => x.name === s.name);
	// Until its checks are here: the overview can say first that it connected.
	const unknown =
		s.done.length + s.missing.length === 0 &&
		!(row?.state.kind === "Connected" && row.total === 0);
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

			<div className="flex flex-wrap items-center gap-x-6 gap-y-3.5">
				{!unknown && <Progress slot={s} />}
				<Logic key={s.name} slot={s} unknown={unknown} hold={hold} />
			</div>

			<div className="grid grid-cols-[minmax(0,2fr)_minmax(0,1fr)] gap-7 tight:grid-cols-[minmax(0,1fr)_11.5rem] tight:gap-4">
				<SlotChecks
					key={s.name}
					slot={s}
					unknown={unknown}
					hints={overview.hints}
					chosen={view}
					onChoose={(view) => show({ view })}
					filter={filter ?? ""}
					onFilter={(filter) => show({ filter: filter || undefined })}
					onHint={askCheck}
				/>
				<div className="space-y-5.5">
					<SlotItems
						key={s.name}
						slot={s}
						unknown={unknown}
						all={items === "all"}
						onAll={(all) => show({ items: all ? "all" : undefined })}
					/>
					<SlotHints name={s.name} unknown={unknown} overview={overview} />
				</div>
			</div>
			{row && <RequestHintDialog slot={row} asked={asked} onAsk={setAsked} />}
		</main>
	);
}
