import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import {
	ArrowDown,
	ArrowUp,
	Info,
	OctagonPause,
	TriangleAlert,
	Unplug,
	X,
} from "lucide-react";
import { useEffect, useState } from "react";
import {
	activateRoom,
	type ConnState,
	disconnectRoom,
	getOverview,
	type Overview,
	onOverview,
	type SlotRow,
} from "../ipc.ts";
import {
	FILTERS,
	type Filter,
	filterRows,
	loadFilter,
	loadSort,
	logicCell,
	type Sort,
	type SortKey,
	saveFilter,
	saveSort,
	sortRows,
} from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { ChatPanel } from "./chat-panel.tsx";

const route = getRouteApi("/room/$id");

const button =
	"inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-sm font-medium";

/** Opens room `id`: shows it if it's the live one, else activates it first. */
export async function loadOverview(id: string): Promise<Overview> {
	const live = await getOverview();
	if (live?.room_id === id) return live;
	await activateRoom(id);
	const o = await getOverview();
	if (!o) throw new Error(`room ${id} did not activate`);
	return o;
}

/** `ClientStatus` 0/5/10/20/30; null or anything else is Unknown. */
export function goalLabel(status: number | null): string {
	switch (status) {
		case 5:
			return m.overview_goal_connected();
		case 10:
			return m.overview_goal_ready();
		case 20:
			return m.overview_goal_playing();
		case 30:
			return m.overview_goal_goal();
		default:
			return m.overview_goal_unknown();
	}
}

export function stateText(
	state: ConnState,
	now: number,
	locale: string = getLocale(),
): string {
	switch (state.kind) {
		case "Connecting":
			return m.overview_state_connecting();
		case "Connected":
			return m.overview_state_connected();
		case "Reconnecting":
			return m.overview_state_reconnecting({
				seconds: Math.max(0, Math.ceil((state.detail.retry_at - now) / 1000)),
			});
		case "Refused":
			return m.overview_state_refused({ reason: state.detail.join(", ") });
		case "WebTracker":
			return m.overview_state_web_tracker({
				ago: relativeTime(state.detail.updated_at, now, locale),
			});
	}
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
	["day", 86_400],
	["hour", 3_600],
	["minute", 60],
];

/** "—" when null, else "5 minutes ago" in `locale`. */
export function relativeTime(
	then: number | null,
	now: number,
	locale: string,
): string {
	if (then === null) return "—";
	const secs = Math.round((then - now) / 1000);
	const fmt = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
	for (const [unit, size] of UNITS)
		if (Math.abs(secs) >= size)
			return fmt.format(Math.round(secs / size), unit);
	return fmt.format(secs, "second");
}

function SortHeader(props: {
	k: SortKey;
	label: string;
	title?: string;
	sort: Sort;
	onSort: (k: SortKey) => void;
}) {
	const active = props.sort.key === props.k;
	const Arrow = props.sort.dir === "asc" ? ArrowUp : ArrowDown;
	return (
		<th
			scope="col"
			aria-sort={
				active
					? props.sort.dir === "asc"
						? "ascending"
						: "descending"
					: "none"
			}
			className="p-2 font-medium"
		>
			<button
				type="button"
				title={props.title}
				onClick={() => props.onSort(props.k)}
				className="inline-flex items-center gap-1 rounded hover:text-neutral-900"
			>
				{props.label}
				{active && <Arrow aria-hidden size={14} />}
			</button>
		</th>
	);
}

function LogicCell({ id, slot }: { id: string; slot: SlotRow }) {
	const { logic } = slot;
	const { text, title, errors } = logicCell(logic);
	const tone =
		logic?.kind === "Ready"
			? "tabular-nums"
			: logic?.kind === "Failed"
				? "text-red-700"
				: "text-neutral-500";
	return (
		<span className="inline-flex items-center gap-1">
			<span title={title} className={tone}>
				{text}
			</span>
			{slot.stuck && (
				<span
					title={m.overview_logic_stuck_title()}
					className="inline-flex items-center gap-0.5 rounded bg-amber-100 px-1.5 py-0.5 text-xs text-amber-800"
				>
					<OctagonPause aria-hidden size={12} />
					{m.overview_logic_stuck()}
				</span>
			)}
			{errors && (
				<Link
					to="/room/$id/slot/$slot"
					params={{ id, slot: slot.name }}
					// The errors are listed under Details.
					search={{ view: "details" }}
					aria-label={errors}
					title={errors}
					className="rounded text-amber-600 hover:text-amber-800"
				>
					<TriangleAlert aria-hidden size={14} />
				</Link>
			)}
		</span>
	);
}

const BADGE: Record<ConnState["kind"], string> = {
	Connected: "bg-emerald-100 text-emerald-800",
	Connecting: "bg-amber-100 text-amber-800",
	Reconnecting: "bg-amber-100 text-amber-800",
	Refused: "bg-red-100 text-red-800",
	WebTracker: "bg-slate-100 text-slate-800",
};

const BANNER: Record<NonNullable<Overview["banner"]>, () => string> = {
	PasswordRejected: m.overview_banner_password_rejected,
	PasswordUnavailable: m.overview_banner_password_unavailable,
	WebTrackerUnavailable: m.overview_banner_web_tracker_unavailable,
};

const FILTER_LABEL: Record<Filter, () => string> = {
	all: m.overview_filter_all,
	in_logic: m.overview_filter_in_logic,
	stuck: m.overview_filter_stuck,
};

export function RoomOverview() {
	const { id } = route.useParams();
	const loaded = route.useLoaderData();
	const navigate = useNavigate();
	const [live, setLive] = useState<Overview | null>(null);
	const [now, setNow] = useState(Date.now);
	const [error, setError] = useState<string | null>(null);
	const [sort, setSort] = useState(() => loadSort());
	const [filter, setFilter] = useState(() => loadFilter());
	/** The notice server the user dismissed; a newer notice shows again. */
	const [dismissed, setDismissed] = useState<string | null>(null);
	// Events are newer than the loader's snapshot; ignore another room's.
	const o = live?.room_id === id ? live : loaded;

	useEffect(() => {
		const unlisten = onOverview(setLive);
		return () => {
			unlisten.then((f) => f());
		};
	}, []);

	useEffect(() => {
		const t = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(t);
	}, []);

	async function disconnect() {
		try {
			await disconnectRoom();
			await navigate({ to: "/" });
		} catch {
			setError(m.overview_disconnect_failed());
		}
	}

	function onSort(key: SortKey) {
		const next: Sort = {
			key,
			dir: sort.key === key && sort.dir === "asc" ? "desc" : "asc",
		};
		setSort(next);
		saveSort(next);
	}

	const locale = getLocale();
	const notice =
		o.notice && o.notice.detail.server !== dismissed ? o.notice : null;
	const sorted = filterRows(sortRows(o.slots, sort.key, sort.dir), filter);
	const groups = [
		{ label: m.overview_group_mine(), rows: sorted.filter((s) => s.mine) },
		{ label: m.overview_group_others(), rows: sorted.filter((s) => !s.mine) },
	].filter((g) => g.rows.length > 0);
	const sortable = { sort, onSort };
	const connected = o.slots.filter((s) => s.state.kind === "Connected").length;
	// Web tracker rows aren't connections: count them apart.
	const tracked = o.slots.filter((s) => s.state.kind === "WebTracker").length;
	const stuck = o.slots.filter((s) => s.stuck).length;
	const summary = [
		m.overview_summary({ connected, total: o.slots.length - tracked }),
		tracked > 0 && m.overview_summary_web_tracker({ count: tracked }),
		stuck > 0 && m.overview_summary_stuck({ count: stuck }),
	]
		.filter(Boolean)
		.join(" · ");

	return (
		<main className="mx-auto max-w-screen-2xl p-4">
			<div className="mb-4 flex flex-wrap items-center justify-between gap-2">
				<div>
					<h2 className="text-xl font-semibold">
						{m.overview_heading({ seed: o.seed_name })}
					</h2>
					<p className="text-sm text-neutral-600">{summary}</p>
				</div>
				<div className="flex items-center gap-3">
					<Link to="/" className="text-sm underline">
						{m.rooms_back()}
					</Link>
					<Link
						to="/room/$id/hints"
						params={{ id }}
						className="text-sm underline"
					>
						{m.hints_link({ count: o.hints.filter((h) => !h.found).length })}
					</Link>
					<Link
						to="/room/$id/edit"
						params={{ id }}
						search={{ from: "room" }}
						className="text-sm underline"
					>
						{m.overview_edit()}
					</Link>
					<button
						type="button"
						onClick={disconnect}
						className={`${button} border border-neutral-300 hover:bg-neutral-100`}
					>
						<Unplug aria-hidden size={16} />
						{m.overview_disconnect()}
					</button>
				</div>
			</div>

			{[o.banner && BANNER[o.banner](), error].map(
				(text) =>
					text && (
						<p
							key={text}
							role="alert"
							className="mb-4 flex items-center gap-2 rounded border border-amber-300 bg-amber-50 p-3 text-sm"
						>
							<TriangleAlert aria-hidden size={16} />
							{text}
						</p>
					),
			)}

			<div role="status" aria-live="polite">
				{notice && (
					<p className="mb-4 flex items-center gap-2 rounded border border-sky-300 bg-sky-50 p-3 text-sm">
						<Info aria-hidden size={16} />
						<span className="grow">
							{m.overview_notice_port_changed({
								server: notice.detail.server,
							})}
						</span>
						<button
							type="button"
							onClick={() => setDismissed(notice.detail.server)}
							aria-label={m.overview_notice_dismiss()}
							className="rounded p-1 hover:bg-sky-100"
						>
							<X aria-hidden size={16} />
						</button>
					</p>
				)}
			</div>

			<div className="grid gap-4 min-[1100px]:grid-cols-[minmax(0,1fr)_24rem] min-[1100px]:items-start">
				<div className="min-w-0 overflow-x-auto">
					<div className="mb-2 flex items-center gap-2 text-sm">
						<label htmlFor="overview-filter">{m.overview_filter_label()}</label>
						<select
							id="overview-filter"
							className="rounded border border-neutral-300 px-2 py-1.5"
							value={filter}
							onChange={(e) => {
								const next = e.target.value as Filter;
								setFilter(next);
								saveFilter(next);
							}}
						>
							{FILTERS.map((f) => (
								<option key={f} value={f}>
									{FILTER_LABEL[f]()}
								</option>
							))}
						</select>
					</div>
					{groups.length === 0 && o.slots.length > 0 ? (
						<p className="p-2 text-sm text-neutral-600">
							{m.overview_filter_empty()}
						</p>
					) : (
						<table className="w-full text-left text-sm">
							<thead className="border-b border-neutral-300 text-neutral-600">
								<tr>
									<SortHeader
										k="player"
										label={m.overview_col_player()}
										{...sortable}
									/>
									<SortHeader
										k="game"
										label={m.overview_col_game()}
										{...sortable}
									/>
									<th scope="col" className="p-2 font-medium">
										{m.overview_col_state()}
									</th>
									<SortHeader
										k="percent"
										label={m.overview_col_checks()}
										{...sortable}
									/>
									<SortHeader
										k="logic"
										label={m.overview_col_logic()}
										title={m.overview_col_logic_title()}
										{...sortable}
									/>
									<SortHeader
										k="goal"
										label={m.overview_col_status()}
										{...sortable}
									/>
									<SortHeader
										k="activity"
										label={m.overview_col_last_sent()}
										title={m.overview_col_last_sent_title()}
										{...sortable}
									/>
								</tr>
							</thead>
							<tbody className="divide-y divide-neutral-200">
								{groups.map((g) => [
									<tr key={`group-${g.label}`} className="bg-neutral-50">
										<th
											scope="colgroup"
											colSpan={7}
											className="p-2 text-xs font-semibold uppercase tracking-wide text-neutral-500"
										>
											{g.label}
										</th>
									</tr>,
									...g.rows.map((s) => (
										<tr key={s.name}>
											<th scope="row" className="p-2 font-medium">
												{s.mine ? (
													<Link
														to="/room/$id/slot/$slot"
														params={{ id, slot: s.name }}
														className="underline"
													>
														{s.name}
													</Link>
												) : (
													s.name
												)}
											</th>
											<td className="p-2">{s.game}</td>
											<td className="p-2">
												<span
													className={`rounded px-1.5 py-0.5 text-xs ${BADGE[s.state.kind]}`}
												>
													{stateText(s.state, now)}
												</span>
											</td>
											<td className="p-2">
												<span className="tabular-nums">
													{s.checked}/{s.total}
												</span>
												<progress
													aria-hidden
													value={s.checked}
													max={s.total || 1}
													className="block h-1.5 w-24 accent-emerald-600"
												/>
											</td>
											<td className="p-2">
												<LogicCell id={id} slot={s} />
											</td>
											<td className="p-2">{goalLabel(s.goal_status)}</td>
											<td className="p-2">
												{s.last_sent === null ? (
													"—"
												) : (
													<time dateTime={new Date(s.last_sent).toISOString()}>
														{relativeTime(s.last_sent, now, locale)}
													</time>
												)}
											</td>
										</tr>
									)),
								])}
							</tbody>
						</table>
					)}
				</div>
				<ChatPanel overview={o} now={now} />
			</div>
		</main>
	);
}
