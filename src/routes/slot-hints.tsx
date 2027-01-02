import { useState } from "react";
import type { HintRow, Overview } from "../ipc.ts";
import { fold } from "../jump.ts";
import { m } from "../paraglide/messages.js";
import { FilterField } from "../ui.tsx";
import {
	HintStates,
	type HintsSearch,
	HintTables,
	hintTables,
} from "./hints.tsx";

/** The hints about one of your games: what it needs, then what it holds for others. */
export function SlotHints(props: {
	name: string;
	/** The game never connected. */
	unknown: boolean;
	overview: Overview;
	state: HintsSearch["state"];
	onState: (state: HintsSearch["state"]) => void;
}) {
	const { name, state, overview: o } = props;
	const [filter, setFilter] = useState("");
	const row = o.slots.find((s) => s.name === name);
	const mine = o.slots.filter((s) => s.mine).map((s) => s.name);
	const query = fold(filter.trim());
	const has = (h: HintRow) =>
		[h.item, h.location, h.entrance, h.receiving, h.finding].some((text) =>
			fold(text).includes(query),
		);
	const tables = hintTables(o.hints.filter(has), mine, { slot: name, state });
	const count = tables.need.length + tables.others.length;
	return (
		<>
			<div className="flex flex-wrap items-center gap-2">
				<HintStates state={state} onChange={props.onState} />
				<FilterField
					label={m.hints_filter_text()}
					value={filter}
					onChange={setFilter}
				/>
			</div>
			{!props.unknown && row && (
				<p className="text-dim">
					{m.slot_hints_points({
						points: row.hint_points ?? 0,
						cost: row.hint_cost ?? 0,
					})}
				</p>
			)}
			{/* Always there, so that it is announced; takes no room while empty. */}
			<p role="status" className="text-dim empty:absolute">
				{count === 0 &&
					(props.unknown
						? m.sidebar_not_connected()
						: query || state
							? m.hints_filter_empty()
							: m.slot_hints_empty())}
			</p>
			<HintTables tables={tables} mine={mine} />
		</>
	);
}
