import { useState } from "react";
import type { ReceivedItem, SlotDetail } from "../ipc.ts";
import { fold } from "../jump.ts";
import type { Sort } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { FilterField, PressedGroup } from "../ui.tsx";
import { itemKind, Part, partClass } from "./chat-panel.tsx";
import {
	cell,
	head,
	relativeTime,
	SortHeader,
	senderText,
	Table,
	useNow,
} from "./room.tsx";
import { KINDS, type Kind, useTypedFilter } from "./slot-checks.tsx";

const KIND: Record<Kind, { label: () => string; flags: number }> = {
	progression: { label: m.slot_items_kind_progression, flags: 1 },
	useful: { label: m.slot_items_kind_useful, flags: 2 },
	trap: { label: m.slot_items_kind_trap, flags: 4 },
	filler: { label: m.slot_items_kind_filler, flags: 0 },
};

type Column = "name" | "count" | "newest";

/** The items of `kind`, all without one, with `filter` in their name, sorted. */
export function shownItems(
	items: ReceivedItem[],
	{ kind, filter }: { kind?: Kind; filter: string },
	{ key, dir }: Sort<Column>,
): ReceivedItem[] {
	const query = fold(filter.trim());
	const sign = dir === "asc" ? 1 : -1;
	return items
		.filter(
			(it) =>
				(!kind || itemKind(it.flags) === kind) && fold(it.name).includes(query),
		)
		.sort(
			(a, b) =>
				sign *
					(key === "name"
						? a.name.localeCompare(b.name)
						: key === "count"
							? a.count - b.count
							: a.index - b.index) || b.index - a.index,
		);
}

/** Every item the slot received, once each: how many, and who sent the last one. */
export function SlotItems(props: {
	slot: SlotDetail;
	/** The game never connected. */
	unknown: boolean;
	kind: Kind | undefined;
	onKind: (kind: Kind | undefined) => void;
	/** The address's filter. */
	filter: string;
	onFilter: (filter: string | undefined) => void;
}) {
	const { slot, kind } = props;
	const now = useNow();
	const [filter, field] = useTypedFilter(props.filter, props.onFilter);
	const [sort, setSort] = useState<Sort<Column>>({
		key: "newest",
		dir: "desc",
	});
	const sorting = {
		sort,
		onSort: (key: Column) =>
			setSort((s) => ({
				key,
				// The first click gives the newest, or the most.
				dir:
					s.key === key
						? s.dir === "asc"
							? "desc"
							: "asc"
						: key === "name"
							? "asc"
							: "desc",
			})),
	};
	if (slot.items.length === 0)
		return (
			<p className="text-dim">
				{props.unknown ? m.sidebar_not_connected() : m.slot_items_empty()}
			</p>
		);
	const shown = shownItems(slot.items, { kind, filter }, sort);
	return (
		<>
			<div className="flex flex-wrap gap-2">
				<PressedGroup
					label={m.slot_items_kind()}
					options={[
						["all", m.slot_items_kind_all()],
						...KINDS.map((k): [Kind, React.ReactNode] => [
							k,
							<span
								key={k}
								className={partClass({
									kind: "item",
									text: "",
									flags: KIND[k].flags,
								})}
							>
								{KIND[k].label()}
							</span>,
						]),
					]}
					value={kind ?? "all"}
					onChange={(k) => props.onKind(k === "all" ? undefined : k)}
				/>
				<FilterField label={m.slot_items_filter()} {...field} />
			</div>
			{/* Always there, so that it is announced; takes no room while empty. */}
			<p role="status" className="text-dim empty:absolute">
				{shown.length === 0 && m.slot_items_filter_empty()}
			</p>
			{shown.length > 0 && (
				<Table
					caption={m.slot_items_heading()}
					headers={
						<>
							<SortHeader
								{...sorting}
								width="w-[42%]"
								by={[{ k: "name", label: m.slot_items_col_item() }]}
							/>
							<SortHeader
								{...sorting}
								width="w-[14%]"
								by={[{ k: "count", label: m.slot_items_col_count() }]}
							/>
							<th scope="col" className={head}>
								<span className="inline-flex min-h-6 items-center leading-4.5">
									{m.slot_items_col_from()}
								</span>
							</th>
							<SortHeader
								{...sorting}
								width="w-[18%]"
								by={[
									{
										k: "newest",
										label: m.slot_items_col_when(),
										title: m.slot_items_when_title(),
									},
								]}
							/>
						</>
					}
				>
					{shown.map((it) => (
						<tr key={it.name}>
							<th scope="row" className={`${cell} text-left font-normal`}>
								<Part p={{ kind: "item", text: it.name, flags: it.flags }} />
							</th>
							<td className={`${cell} tabular-nums`}>{it.count}</td>
							<td className={`${cell} text-dim`}>
								{senderText(it, slot.name)}
							</td>
							<td className={`${cell} text-dim`}>
								{it.time === null ? (
									m.slot_items_earlier()
								) : (
									<time dateTime={new Date(it.time).toISOString()}>
										{relativeTime(it.time, now)}
									</time>
								)}
							</td>
						</tr>
					))}
				</Table>
			)}
		</>
	);
}
