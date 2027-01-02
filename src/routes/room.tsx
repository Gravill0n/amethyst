import { getRouteApi, Link, useRouterState } from "@tanstack/react-router";
import {
	ArrowDown,
	ArrowUp,
	Flag,
	Info,
	Lock,
	Moon,
	TriangleAlert,
	X,
} from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { ConnState, Overview, ReceivedItem, SlotRow } from "../ipc.ts";
import { connect, currentOverview, reopen, useOverview } from "../live.ts";
import {
	FILTERS,
	type Filter,
	filterRows,
	hintsAvailable,
	inLogicOf,
	isLocked,
	isSlotLock,
	keptBy,
	loadFilter,
	loadSort,
	logicCell,
	logicOf,
	neverConnected,
	type Sort,
	type SortKey,
	saveFilter,
	saveSort,
	sortRows,
	unlockHint,
	unlockItem,
} from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { PageHeader, PressedGroup, ProgressBar, useKeptFocus } from "../ui.tsx";
import { Part } from "./chat-panel.tsx";
import { Alert, primary, secondary } from "./room-form.tsx";

const route = getRouteApi("/room/$id");

/** The overview's `?player=`: another player, whose row gets the focus. */
export const validateRoomSearch = ({
	player,
}: Record<string, unknown>): { player?: string } => ({
	player: typeof player === "string" && player ? player : undefined,
});

/** Connects room `id`, or opens it again after it closed; `error` says why it isn't connected after
 * all. */
export function useConnect(id: string, closed = false) {
	const [pending, setPending] = useState(false);
	const [error, setError] = useState<string | null>(null);

	async function run() {
		if (pending) return;
		setPending(true);
		setError(null);
		try {
			await (closed ? reopen : connect)(id);
			if (currentOverview()?.banner === "PasswordUnavailable")
				setError(m.overview_password_still());
		} catch {
			setError(closed ? m.closed_failed() : m.rooms_connect_failed());
		} finally {
			setPending(false);
		}
	}
	return { pending, error, run };
}

/** What a page of room `id` shows while that room isn't the connected one: going back in the history
 * must not connect it by itself. */
export function NotConnected({ id }: { id: string }) {
	const { pending, error, run } = useConnect(id);
	const main = useRef<HTMLElement>(null);
	// Once connected, the room's page takes the place of this one and of its button: the page column
	// gets the focus, as on any new page.
	useEffect(() => {
		const column = main.current?.parentElement;
		return () => {
			if (document.activeElement === document.body) column?.focus();
		};
	}, []);
	return (
		<main ref={main} className={page}>
			<PageHeader title={m.not_connected_heading()} />
			<p className="text-dim">{m.not_connected_body()}</p>
			<Alert text={error} />
			<div className="flex items-center gap-4">
				<button
					type="button"
					onClick={run}
					aria-disabled={pending}
					aria-busy={pending}
					className={`${primary} aria-disabled:opacity-50`}
				>
					{m.rooms_connect()}
				</button>
				<Link to="/" className="underline">
					{m.rooms_back()}
				</Link>
			</div>
		</main>
	);
}

/** `ClientStatus` 0/5/10/20/30; null or anything else is Unknown. */
export function goalLabel(status: number | null): string {
	switch (status) {
		case 0:
			return m.overview_goal_offline();
		case 5:
			return m.overview_goal_connected();
		case 10:
			return m.overview_goal_ready();
		case 20:
			return m.overview_goal_playing();
		case GOAL:
			return m.overview_goal_goal();
		default:
			return m.overview_goal_unknown();
	}
}

/** What is wrong with a connection, null if nothing is. */
export function trouble(state: ConnState, now: number): string | null {
	switch (state.kind) {
		case "Connecting":
			return m.overview_state_connecting();
		case "Reconnecting":
			return m.overview_state_reconnecting({
				seconds: Math.max(0, Math.ceil((state.detail.retry_at - now) / 1000)),
			});
		case "Refused":
			return m.overview_state_refused({ reason: state.detail.join(", ") });
		case "Closed":
			return m.overview_state_closed();
		default:
			return null;
	}
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
	["day", 86_400],
	["hour", 3_600],
	["minute", 60],
];

/** The time, every second. */
export function useNow(): number {
	const [now, setNow] = useState(Date.now);
	useEffect(() => {
		const t = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(t);
	}, []);
	return now;
}

/** "5 min. ago" in `locale`, "now" under a minute. */
export function relativeTime(
	then: number,
	now: number,
	locale: string = getLocale(),
): string {
	const secs = Math.round((then - now) / 1000);
	const fmt = new Intl.RelativeTimeFormat(locale, {
		numeric: "auto",
		style: "short",
	});
	for (const [unit, size] of UNITS)
		if (Math.abs(secs) >= size)
			return fmt.format(Math.round(secs / size), unit);
	return fmt.format(0, "second");
}

/** "301 checks in logic across your 8 games. Gravi_Emerald is stuck." */
function summary(o: Overview, now: number): string {
	const mine = o.slots.filter((s) => s.mine);
	const locked = mine.filter(isLocked).length;
	// Those with something to do: a game that locks others has nothing of its own.
	const games = mine.filter((s) => !isLocked(s) && !isSlotLock(s.game)).length;
	const counts = mine.flatMap((s) => inLogicOf(s) ?? []);
	const checks = counts.reduce((a, b) => a + b, 0);
	const stuck = mine.filter((s) => s.stuck);
	// All of them come from the same reading of the tracker.
	const tracked = o.slots.flatMap((s) =>
		s.state.kind === "WebTracker" ? s.state.detail.updated_at : [],
	);
	return [
		counts.length === 0
			? m.rooms_games({ count: mine.length, seed: o.seed_name })
			: counts.length < games
				? m.overview_summary_partial({
						checks,
						ready: counts.length,
						total: games,
					})
				: m.overview_summary({ checks, games }),
		locked > 0 && m.lock_summary({ count: locked }),
		stuck.length === 1 && m.overview_summary_stuck_one({ name: stuck[0].name }),
		stuck.length > 1 && m.overview_summary_stuck({ count: stuck.length }),
		tracked.length > 0 &&
			m.overview_summary_web_tracker({
				count: tracked.length,
				ago: relativeTime(Math.max(...tracked), now),
			}),
	]
		.filter(Boolean)
		.join(" ");
}

export const BANNER: Record<NonNullable<Overview["banner"]>, () => string> = {
	PasswordRejected: m.overview_banner_password_rejected,
	PasswordUnavailable: m.overview_banner_password_unavailable,
	WebTrackerUnavailable: m.overview_banner_web_tracker_unavailable,
};

const FILTER_LABEL: Record<Filter, () => string> = {
	all: m.overview_filter_all,
	in_logic: m.overview_filter_in_logic,
	stuck: m.overview_filter_stuck,
};

const GOAL = 30;

const page = "max-w-5xl space-y-4.5 p-4 leading-5.5 outline-none";
export const head =
	"px-2.5 py-1.5 text-left font-normal tight:px-1.5 tight:text-[13px]";
export const cell = "h-11.5 px-2.5 py-1 tight:px-1.5";
/** The second line of a cell. */
export const small = "block text-[13px] leading-4.5";

type Sorting<K> = { sort: Sort<K>; onSort: (k: K) => void };

/** A column that sorts by its value, or by either of the two that its cells show. */
export function SortHeader<K extends string>(
	props: Sorting<K> & {
		width: string;
		by: { k: K; label: string; title?: string }[];
	},
) {
	const { sort, onSort, width, by } = props;
	const Arrow = sort.dir === "asc" ? ArrowUp : ArrowDown;
	const active = by.some(({ k }) => k === sort.key);
	return (
		<th
			scope="col"
			aria-sort={
				!active ? "none" : sort.dir === "asc" ? "ascending" : "descending"
			}
			className={`${head} ${width}`}
		>
			<span className="flex flex-wrap gap-x-3">
				{by.map(({ k, label, title }) => (
					<button
						key={k}
						type="button"
						title={title}
						// Which of the two it is.
						aria-current={(by.length > 1 && k === sort.key) || undefined}
						onClick={() => onSort(k)}
						className="flex min-h-6 flex-wrap items-center gap-x-1 rounded text-left leading-4.5 hover:text-ink"
					>
						{label}
						{k === sort.key && (
							<Arrow aria-hidden size={14} className="shrink-0" />
						)}
					</button>
				))}
			</span>
		</th>
	);
}

/** One of a page's two tables, each with its own columns. */
export function Table(props: {
	caption: string;
	headers: ReactNode;
	children: ReactNode;
}) {
	return (
		<table className="w-full table-fixed wrap-anywhere">
			<caption className="sr-only">{props.caption}</caption>
			<thead className="border-b border-line align-bottom text-sm text-dim">
				<tr>{props.headers}</tr>
			</thead>
			<tbody className="divide-y divide-raised border-b border-raised">
				{props.children}
			</tbody>
		</table>
	);
}

export function Trouble({ state, now }: { state: ConnState; now: number }) {
	const text = trouble(state, now);
	return (
		text && (
			<span
				className={`${small} ${state.kind === "Refused" ? "text-danger" : "text-warn"}`}
			>
				{text}
			</span>
		)
	);
}

function ChecksCell({ s }: { s: SlotRow }) {
	if (neverConnected(s)) return <td className={`${cell} text-dim`}>—</td>;
	return (
		<td className={cell}>
			<span className="block text-sm leading-4 tabular-nums">
				{s.checked}{" "}
				<span className="text-dim">
					{m.overview_of_total({ total: s.total })}
				</span>
			</span>
			{/* The numbers say it. */}
			<span aria-hidden className="mt-1.25 block pr-3 tight:pr-1">
				<ProgressBar
					height="h-1.5"
					done={s.checked}
					inLogic={inLogicOf(s)}
					total={s.total}
				/>
			</span>
		</td>
	);
}

export const Locked = () => (
	// The icon goes above the word when the column is too narrow for both.
	<span className="flex flex-wrap items-center gap-x-1.5 text-sm text-dim">
		<Lock aria-hidden size={15} className="shrink-0" />
		{m.lock_locked()}
	</span>
);

/** What a locked slot waits for: where it is once hinted, else a way to ask. */
export function Unlock({ o, s }: { o: Overview; s: SlotRow }) {
	const item = unlockItem(s.name);
	const hint = unlockHint(o.hints, s);
	return (
		<span className="text-dim">
			{m.lock_needs({ item })}{" "}
			{hint
				? m.lock_hinted({ location: hint.location, player: hint.finding })
				: s.lock && (
						<Link
							to="/room/$id/slot/$slot"
							params={{ id: o.room_id, slot: s.lock.by }}
							search={{ hint: item }}
							aria-label={m.hints_request_for({ name: item })}
							className="text-accent underline"
						>
							{m.hints_request_heading()}
						</Link>
					)}
		</span>
	);
}

function Logic({ o, s }: { o: Overview; s: SlotRow }) {
	if (isLocked(s)) return <Locked />;
	if (isSlotLock(s.game)) {
		const games = keptBy(o, s.name);
		const open = games.filter((g) => !isLocked(g)).length;
		return (
			<span className="text-dim tabular-nums">
				<span aria-hidden>
					{games.length > 0 ? `${open}/${games.length}` : "—"}
				</span>
				<span className="sr-only">
					{m.lock_count({ open, total: games.length })}
				</span>
			</span>
		);
	}
	if (s.stuck)
		return (
			<span
				title={m.overview_logic_stuck_title()}
				className="font-bold text-warn"
			>
				{m.overview_logic_stuck()}
			</span>
		);
	const logic = logicOf(s);
	const { text, why } = logicCell(logic);
	const tone =
		logic?.kind === "Ready" && logic.detail.in_logic > 0
			? "text-[17px] font-bold text-ok tabular-nums"
			: "text-dim";
	return (
		<span title={why} className={tone}>
			{logic?.kind === "Loading" ? (
				<>
					<span className="text-sm tight:sr-only">{text}</span>
					<span aria-hidden className="hidden tight:inline">
						…
					</span>
				</>
			) : (
				text
			)}
			{why && <span className="sr-only"> ({why})</span>}
		</span>
	);
}

/** Who found an item that your game `owner` received. */
export const senderText = ({ sender }: ReceivedItem, owner: string) =>
	sender === null
		? m.overview_item_from_server()
		: sender === owner
			? m.slot_items_from_yourself()
			: m.overview_item_from({ name: sender });

function LastItem(props: { item: ReceivedItem; owner: string; now: number }) {
	const { item, owner, now } = props;
	return (
		<>
			<Part p={{ kind: "item", text: item.name, flags: item.flags }} />
			<span className={`${small} text-dim`}>
				{senderText(item, owner)}
				{item.time !== null && (
					<>
						{" · "}
						<time dateTime={new Date(item.time).toISOString()}>
							{relativeTime(item.time, now)}
						</time>
					</>
				)}
			</span>
		</>
	);
}

/** One of your games: its connection takes the place of its game's name when something is wrong. */
function MyRow(props: { o: Overview; s: SlotRow; now: number }) {
	const { o, s, now } = props;
	const hints = hintsAvailable(s);
	return (
		<tr>
			<th scope="row" className={`${cell} text-left font-normal`}>
				<Link
					to="/room/$id/slot/$slot"
					params={{ id: o.room_id, slot: s.name }}
					className="font-semibold text-accent underline"
				>
					{s.name}
				</Link>{" "}
				{s.goal_status === GOAL && (
					<span className="inline-flex items-center gap-1 text-[13px] leading-4.5 text-accent">
						<Flag aria-hidden size={13} className="shrink-0" />
						{goalLabel(GOAL)}
					</span>
				)}
				{trouble(s.state, now) ? (
					<Trouble state={s.state} now={now} />
				) : (
					<span className={`${small} text-dim`}>{s.game}</span>
				)}
				{isLocked(s) && (
					<span className={small}>
						<Unlock o={o} s={s} />
					</span>
				)}
			</th>
			<ChecksCell s={s} />
			<td className={cell}>
				<Logic o={o} s={s} />
			</td>
			<td className={`${cell} tabular-nums ${hints ? "" : "text-dim"}`}>
				{hints === null
					? "—"
					: hints === Number.POSITIVE_INFINITY
						? m.overview_hints_free()
						: hints}
			</td>
			<td className={cell}>
				{s.last_item ? (
					<LastItem item={s.last_item} owner={s.name} now={now} />
				) : (
					<span className="text-dim">—</span>
				)}
			</td>
		</tr>
	);
}

const STATUS_CLASS: Record<number, string> = {
	0: "text-warn",
	[GOAL]: "font-semibold text-accent",
};

function OtherRow(props: {
	s: SlotRow;
	now: number;
	/** The visit that asks for this row, if any: each one gives it the focus. */
	visit: string | undefined;
}) {
	const { s, now, visit } = props;
	const row = useRef<HTMLTableRowElement>(null);
	useEffect(() => {
		if (!visit) return;
		row.current?.focus({ preventScroll: true });
		row.current?.scrollIntoView({ block: "center" });
	}, [visit]);
	return (
		<tr
			ref={row}
			tabIndex={visit ? -1 : undefined}
			className="-outline-offset-2"
		>
			<th scope="row" className={`${cell} text-left font-semibold text-other`}>
				{s.name}
			</th>
			<td className={cell}>{s.game}</td>
			<ChecksCell s={s} />
			<td className={cell}>
				<span className={STATUS_CLASS[s.goal_status ?? -1]}>
					{goalLabel(s.goal_status)}
				</span>
				{isLocked(s) && <Locked />}
				<Trouble state={s.state} now={now} />
				{s.last_sent !== null && (
					<time
						dateTime={new Date(s.last_sent).toISOString()}
						className={`${small} text-dim`}
					>
						{m.overview_last_sent({ ago: relativeTime(s.last_sent, now) })}
					</time>
				)}
			</td>
		</tr>
	);
}

export function RoomOverview() {
	const { id } = route.useParams();
	const { player } = route.useSearch();
	const navigate = route.useNavigate();
	// Known once the page is shown and scrolled, and only then: leaving the page isn't a visit.
	const visit = useRouterState({
		select: (s) => s.resolvedLocation?.state.__TSR_key,
	});
	const o = useOverview(id);
	const main = useRef<HTMLElement>(null);
	const now = useNow();
	const [sort, setSort] = useState(() => loadSort());
	const [chosen, setFilter] = useState(() => loadFilter());
	// The other filters are about your games: they hide every other player.
	const filter = player ? "all" : chosen;
	/** The notice server the user dismissed; a newer notice shows again. */
	const [dismissed, setDismissed] = useState<string | null>(null);
	const { pending, error, run } = useConnect(id, o?.closed);
	const keepFocus = useKeptFocus(main);

	function onSort(key: SortKey) {
		const next: Sort = {
			key,
			dir: sort.key === key && sort.dir === "asc" ? "desc" : "asc",
		};
		setSort(next);
		saveSort(next);
	}

	async function onTryAgain() {
		await run();
		// The button that had the focus went with the banner.
		const now = currentOverview();
		if (now?.banner !== "PasswordUnavailable" && !now?.closed)
			main.current?.focus({ preventScroll: true });
	}

	if (!o) return <NotConnected id={id} />;

	const notice =
		o.notice && o.notice.detail.server !== dismissed ? o.notice : null;
	const rows = filterRows(sortRows(o.slots, sort.key, sort.dir), filter);
	const mine = rows.filter((s) => s.mine);
	const others = rows.filter((s) => !s.mine);
	const sorting = { sort, onSort };
	const checks = [{ k: "percent" as const, label: m.overview_col_checks() }];

	return (
		<main ref={main} tabIndex={-1} className={page} {...keepFocus}>
			<PageHeader
				title={m.sidebar_overview()}
				sub={o.slots.length > 0 ? summary(o, now) : undefined}
			>
				{o.slots.length > 0 && (
					<PressedGroup
						label={m.overview_filter_label()}
						options={FILTERS.map((f) => [f, FILTER_LABEL[f]()])}
						value={filter}
						onChange={(f) => {
							setFilter(f);
							saveFilter(f);
							if (player)
								navigate({ search: {}, replace: true, resetScroll: false });
						}}
					/>
				)}
			</PageHeader>

			{o.banner && (
				<div
					role="alert"
					className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded border border-warn bg-panel p-3"
				>
					<p className="flex flex-1 basis-70 items-center gap-2">
						<TriangleAlert aria-hidden size={16} className="shrink-0" />
						{BANNER[o.banner]()}
					</p>{" "}
					{o.banner === "PasswordRejected" && (
						<Link to="/room/$id/edit" params={{ id }} className={secondary}>
							{m.overview_edit()}
						</Link>
					)}
					{o.banner === "PasswordUnavailable" && (
						<button
							type="button"
							onClick={onTryAgain}
							aria-disabled={pending}
							aria-busy={pending}
							className={`${secondary} aria-disabled:opacity-50`}
						>
							{m.overview_try_again()}
						</button>
					)}
				</div>
			)}
			{o.closed && (
				<div className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded border border-warn bg-panel p-3">
					<p className="flex flex-1 basis-70 items-center gap-2">
						<Moon aria-hidden size={16} className="shrink-0" />
						{pending
							? m.closed_opening()
							: `${m.closed_heading()}. ${m.closed_kept()}`}
					</p>
					<button
						type="button"
						onClick={onTryAgain}
						aria-disabled={pending}
						aria-busy={pending}
						className={`${secondary} aria-disabled:opacity-50`}
					>
						{m.closed_reopen()}
					</button>
				</div>
			)}
			{(o.closed || o.banner === "PasswordUnavailable") && (
				<Alert text={error} />
			)}

			{/* Always there, so that a notice is announced; takes no room while empty. */}
			<div role="status" aria-live="polite" className="empty:absolute">
				{notice && (
					<p className="flex items-center gap-2 rounded border border-accent bg-panel p-3">
						<Info aria-hidden size={16} className="shrink-0" />
						<span className="min-w-0 grow">
							{m.overview_notice_port_changed({
								server: notice.detail.server,
							})}
						</span>
						<button
							type="button"
							onClick={() => {
								setDismissed(notice.detail.server);
								// The button goes with its notice.
								main.current?.focus({ preventScroll: true });
							}}
							aria-label={m.overview_notice_dismiss()}
							className="rounded p-1 hover:bg-raised"
						>
							<X aria-hidden size={16} />
						</button>
					</p>
				)}
			</div>

			{rows.length === 0 && o.slots.length > 0 && (
				<p className="text-dim">{m.overview_filter_empty()}</p>
			)}

			{mine.length > 0 && (
				<Table
					caption={m.sidebar_games()}
					headers={
						<>
							<SortHeader
								{...sorting}
								width="w-[27%]"
								by={[{ k: "player", label: m.sidebar_games() }]}
							/>
							<SortHeader
								{...sorting}
								width="w-[22%] tight:w-[21%]"
								by={checks}
							/>
							<SortHeader
								{...sorting}
								width="w-[14%] tight:w-[15%]"
								by={[
									{
										k: "logic",
										label: m.overview_col_logic(),
										title: m.overview_col_logic_title(),
									},
								]}
							/>
							<SortHeader
								{...sorting}
								width="w-[12%] tight:w-[14%]"
								by={[
									{
										k: "hints",
										label: m.overview_col_hints(),
										title: m.overview_col_hints_title(),
									},
								]}
							/>
							<th scope="col" className={head}>
								<span className="inline-flex min-h-6 items-center leading-4.5">
									{m.overview_col_last_item()}
								</span>
							</th>
						</>
					}
				>
					{mine.map((s) => (
						<MyRow key={s.name} o={o} s={s} now={now} />
					))}
				</Table>
			)}

			{others.length > 0 && (
				<Table
					caption={m.overview_group_others()}
					headers={
						<>
							<SortHeader
								{...sorting}
								width="w-[28%]"
								by={[{ k: "player", label: m.overview_group_others() }]}
							/>
							<SortHeader
								{...sorting}
								width="w-[24%]"
								by={[{ k: "game", label: m.overview_col_game() }]}
							/>
							<SortHeader {...sorting} width="w-[22%]" by={checks} />
							<SortHeader
								{...sorting}
								width="w-[26%]"
								by={[
									{ k: "goal", label: m.overview_col_status() },
									{
										k: "activity",
										label: m.overview_col_last_sent(),
										title: m.overview_col_last_sent_title(),
									},
								]}
							/>
						</>
					}
				>
					{others.map((s) => (
						<OtherRow
							key={s.name}
							s={s}
							now={now}
							visit={s.name === player ? visit : undefined}
						/>
					))}
				</Table>
			)}
		</main>
	);
}
