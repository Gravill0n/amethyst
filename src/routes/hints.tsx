import { getRouteApi } from "@tanstack/react-router";
import type { HintRow } from "../ipc.ts";
import { useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { PageHeader, PressedGroup } from "../ui.tsx";
import { fill, Part } from "./chat-panel.tsx";
import { RequestHint } from "./request-hint.tsx";
import { cell, head, NotConnected, small, Table } from "./room.tsx";

const route = getRouteApi("/room/$id/hints");

export type HintsSearch = {
	/** One of your games: the hint's receiver or finder. */
	slot?: string;
	/** Absent means to find. */
	state?: "found" | "all";
	/** In old links only. */
	dir?: undefined;
};

/** The hints page's `?slot=&state=`. What it doesn't know is set to undefined: left out, the router
 * would pass it on as it is. Whether `slot` is one of yours is checked by `hintTables`. */
export const validateHintsSearch = ({
	slot,
	state,
}: Record<string, unknown>): HintsSearch => ({
	slot: typeof slot === "string" && slot ? slot : undefined,
	state: state === "found" || state === "all" ? state : undefined,
	dir: undefined,
});

/** The hints that the filters keep, each in one table: those for one of your games, then those that
 * one holds for someone else. With a game picked, only that one counts as yours. A `slot` that is
 * not one of `mine` filters nothing. */
export function hintTables(
	hints: HintRow[],
	mine: string[],
	{ slot, state }: HintsSearch,
) {
	const games = mine.filter((n) => n === slot);
	const yours = new Set(games.length > 0 ? games : mine);
	const shown = hints.filter(
		(h) => state === "all" || h.found === (state === "found"),
	);
	return {
		need: shown.filter((h) => yours.has(h.receiving)),
		others: shown.filter(
			(h) => !yours.has(h.receiving) && yours.has(h.finding),
		),
	};
}

/** By HintStatus; 0 and any other are "Not set". */
const STATUS_LABEL: Record<number, () => string> = {
	10: m.hints_status_no_priority,
	20: m.hints_status_avoid,
	30: m.hints_status_priority,
};

export const hintStatusLabel = (h: HintRow) =>
	h.found
		? m.hints_status_found()
		: (STATUS_LABEL[h.status] ?? m.hints_status_unspecified)();

/** One of the two tables, or nothing without hints. In a tight column the two players' columns go,
 * and their names go under the item and the place: only one of the two forms is ever displayed, so
 * a screen reader meets each name once. */
function HintTable(props: {
	hints: HintRow[];
	mine: string[];
	caption: string;
	/** Headers of the item and of the finder. */
	item: string;
	finder: string;
}) {
	const { hints, mine } = props;
	if (hints.length === 0) return null;
	const player = (name: string) => ({
		kind: "player" as const,
		text: name,
		mine: mine.includes(name),
	});
	const wide = "tight:hidden";
	const tight = `${small} hidden tight:block`;
	return (
		<Table
			caption={props.caption}
			headers={
				<>
					<th scope="col" className={`${head} w-[23%] tight:w-[37%]`}>
						{props.item}
					</th>
					<th scope="col" className={`${head} ${wide} w-[20%]`}>
						{m.hints_col_for()}
					</th>
					<th scope="col" className={`${head} ${wide} w-[19%]`}>
						{props.finder}
					</th>
					<th scope="col" className={head}>
						{m.hints_col_at()}
					</th>
					<th scope="col" className={`${head} w-[14%] tight:w-[23%]`}>
						{m.hints_col_status()}
					</th>
				</>
			}
		>
			{/* Already sorted, those to find first (Overview.hints). */}
			{hints.map((h) => {
				const priority = !h.found && h.status === 30;
				return (
					<tr key={`${h.receiving}\n${h.finding}\n${h.location}\n${h.item}`}>
						<th scope="row" className={`${cell} text-left font-normal`}>
							<Part p={{ kind: "item", text: h.item, flags: h.item_flags }} />{" "}
							<span className={tight}>
								{fill(m.hints_for.parts(), { player: player(h.receiving) })}
							</span>
						</th>
						<td className={`${cell} ${wide}`}>
							<Part p={player(h.receiving)} />
						</td>
						<td className={`${cell} ${wide}`}>
							<Part p={player(h.finding)} />
						</td>
						<td className={cell}>
							<Part p={{ kind: "location", text: h.location }} />{" "}
							{h.entrance && (
								<span className={`${small} text-location`}>
									{m.hints_entrance({ entrance: h.entrance })}
								</span>
							)}{" "}
							<span className={tight}>
								{fill(m.hints_in_world.parts(), { player: player(h.finding) })}
							</span>
						</td>
						<td
							className={`${cell} ${priority ? "font-semibold text-warn" : "text-dim"}`}
						>
							{hintStatusLabel(h)}
						</td>
					</tr>
				);
			})}
		</Table>
	);
}

/** What `hintTables` gives, as its two tables. */
export function HintTables(props: {
	tables: ReturnType<typeof hintTables>;
	mine: string[];
}) {
	const { tables, mine } = props;
	return (
		<>
			<HintTable
				hints={tables.need}
				mine={mine}
				caption={m.hints_need_caption()}
				item={m.hints_need()}
				finder={m.hints_col_world()}
			/>
			<HintTable
				hints={tables.others}
				mine={mine}
				caption={m.hints_others_caption()}
				item={m.hints_others()}
				finder={m.hints_col_your_game()}
			/>
		</>
	);
}

/** Chooses `HintsSearch.state`. */
export function HintStates(props: {
	state: HintsSearch["state"];
	onChange: (state: HintsSearch["state"]) => void;
}) {
	return (
		<PressedGroup
			label={m.hints_filter_state()}
			options={[
				["left", m.hints_state_left()],
				["found", m.hints_state_found()],
				["all", m.hints_state_all()],
			]}
			value={props.state ?? "left"}
			onChange={(v) => props.onChange(v === "left" ? undefined : v)}
		/>
	);
}

export function HintsPage() {
	const { id } = route.useParams();
	const o = useOverview(id);
	const { slot, state } = route.useSearch();
	const navigate = route.useNavigate();

	if (!o) return <NotConnected id={id} />;

	const yours = o.slots.filter((s) => s.mine);
	const mine = yours.map((s) => s.name);
	const tables = hintTables(o.hints, mine, { slot, state });
	const left = hintTables(o.hints, mine, { slot });
	const search = (search: HintsSearch) =>
		navigate({
			search: (prev) => ({ ...prev, ...search }),
			replace: true,
			resetScroll: false,
		});

	return (
		<main className="max-w-5xl space-y-4.5 p-4 leading-5.5">
			<PageHeader
				title={m.hints_heading()}
				sub={
					o.hints.length > 0 &&
					m.hints_left({ count: left.need.length + left.others.length })
				}
			>
				{o.hints.length > 0 && (
					<div className="flex min-w-0 flex-wrap gap-2">
						<select
							aria-label={m.hints_filter_slot()}
							className="h-10 max-w-full min-w-0 rounded-lg border border-line bg-deep px-3"
							value={mine.find((n) => n === slot) ?? ""}
							onChange={(e) => search({ slot: e.target.value || undefined })}
						>
							<option value="">{m.hints_filter_all_games()}</option>
							{mine.map((n) => (
								<option key={n} value={n}>
									{n}
								</option>
							))}
						</select>
						<HintStates state={state} onChange={(state) => search({ state })} />
					</div>
				)}
			</PageHeader>

			{yours.length > 0 && <RequestHint slots={yours} />}

			{tables.need.length + tables.others.length === 0 && (
				<p role="status" className="text-dim">
					{o.hints.length === 0
						? m.hints_empty()
						: state
							? m.hints_filter_empty()
							: m.slot_hints_empty()}
				</p>
			)}
			<HintTables tables={tables} mine={mine} />
		</main>
	);
}
