import { ChevronRight } from "lucide-react";
import { type ReactNode, useId } from "react";
import type { ChatPart, HintRow, Overview, SlotDetail } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import type { MessagePart } from "../paraglide/runtime.js";
import { Part } from "./chat-panel.tsx";
import { relativeTime, senderText, useNow } from "./room.tsx";

/** The hints not found yet that `game`, one of yours, receives or holds. */
const openHints = (hints: HintRow[], game: string) =>
	hints.filter((h) => !h.found && (h.receiving === game || h.finding === game));

function Section(props: {
	title: string;
	/** At the end of the title's line, or under it when there is no room. */
	note?: string;
	children: ReactNode;
}) {
	const id = useId();
	return (
		<section aria-labelledby={id}>
			<div className="mb-2 flex flex-wrap items-baseline justify-between gap-x-3">
				<h2 id={id} className="text-[17px] leading-6">
					{props.title}
				</h2>
				{props.note && <p className="text-sm text-dim">{props.note}</p>}
			</div>
			{props.children}
		</section>
	);
}

/** The slot's newest items, then all of them, counted, on demand. */
export function SlotItems(props: {
	slot: SlotDetail;
	/** The game never connected. */
	unknown: boolean;
	all: boolean;
	onAll: (all: boolean) => void;
}) {
	const { slot, all } = props;
	const now = useNow();
	const total = slot.items.reduce((n, it) => n + it.count, 0);
	return (
		<Section title={m.slot_items_heading()}>
			{total === 0 && (
				<p className="text-dim">
					{props.unknown ? m.sidebar_not_connected() : m.slot_items_empty()}
				</p>
			)}
			<ul className="space-y-1">
				{slot.recent.map((it, i) => (
					<li
						// biome-ignore lint/suspicious/noArrayIndexKey: its number among all those received, which a new one doesn't change.
						key={total - i}
						className="flex min-h-9.5 items-baseline gap-2.5 leading-4.75 tight:flex-wrap tight:justify-between tight:gap-y-0"
					>
						<span className="flex min-w-0 flex-1 flex-col wrap-anywhere tight:contents">
							<span className="tight:basis-full">
								<Part p={{ kind: "item", text: it.name, flags: it.flags }} />
							</span>{" "}
							<span className="text-[13px] text-dim">
								{senderText(it, slot.name)}
							</span>
						</span>{" "}
						{it.time !== null && (
							<time
								dateTime={new Date(it.time).toISOString()}
								className="text-[13px] whitespace-nowrap text-dim"
							>
								{relativeTime(it.time, now)}
							</time>
						)}
					</li>
				))}
			</ul>
			{total > slot.recent.length && (
				<details open={all} className="group mt-1">
					{/* biome-ignore lint/a11y/noStaticElementInteractions: a summary is interactive, and Enter and Space click it */}
					<summary
						onClick={(e) => {
							e.preventDefault();
							props.onAll(!all);
						}}
						className="flex min-h-10 cursor-pointer list-none items-center gap-1.5 rounded text-accent underline"
					>
						<ChevronRight
							aria-hidden
							size={16}
							className="shrink-0 group-open:rotate-90"
						/>
						{m.slot_items_all({ count: total })}
					</summary>
					<ul className="divide-y divide-raised">
						{slot.items.map((it) => (
							<li key={it.name} className="flex justify-between gap-2 py-1">
								<span className="min-w-0 wrap-anywhere">{it.name}</span>{" "}
								<span className="text-dim tabular-nums">×{it.count}</span>
							</li>
						))}
					</ul>
				</details>
			)}
		</Section>
	);
}

/** A whole message, with one of `parts` in place of each of its tags: `{#item/}`. */
export const fill = (message: MessagePart[], parts: Record<string, ChatPart>) =>
	message.map((p) =>
		p.type === "text" ? p.value : <Part key={p.name} p={parts[p.name]} />,
	);

/** The hints not found yet that the slot receives, then those it holds for others. */
export function SlotHints({
	name,
	unknown,
	overview: o,
}: {
	name: string;
	/** The game never connected. */
	unknown: boolean;
	overview: Overview;
}) {
	const row = o.slots.find((s) => s.name === name);
	const open = openHints(o.hints, name);
	const forYou = (h: HintRow) => h.receiving === name;
	return (
		<Section
			title={m.hints_heading()}
			note={
				unknown
					? undefined
					: m.slot_hints_points({
							points: row?.hint_points ?? 0,
							cost: row?.hint_cost ?? 0,
						})
			}
		>
			{open.length === 0 && (
				<p className="text-dim">
					{unknown ? m.sidebar_not_connected() : m.slot_hints_empty()}
				</p>
			)}
			<ul className="space-y-3 leading-5">
				{[...open.filter(forYou), ...open.filter((h) => !forYou(h))].map(
					(h) => {
						const other = forYou(h) ? h.finding : h.receiving;
						const message =
							other === name
								? m.slot_hint_own
								: forYou(h)
									? m.slot_hint_for_you
									: m.slot_hint_from_you;
						return (
							<li
								// A place holds one item.
								key={`${h.finding}\n${h.location}`}
								className="wrap-anywhere"
							>
								{fill(message.parts(), {
									item: { kind: "item", text: h.item, flags: h.item_flags },
									location: { kind: "location", text: h.location },
									player: {
										kind: "player",
										text: other,
										mine: o.slots.some((s) => s.mine && s.name === other),
									},
								})}
							</li>
						);
					},
				)}
			</ul>
		</Section>
	);
}
