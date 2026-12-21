import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
	type ChatEntry,
	type ChatPart,
	getChat,
	type Overview,
	onChat,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { stateText } from "./room.tsx";

const MAX_LINES = 500;

/** `prev` plus `add`, one entry per id, oldest first, the newest 500. */
export function mergeChat(prev: ChatEntry[], add: ChatEntry[]): ChatEntry[] {
	const byId = new Map(prev.map((e) => [e.id, e]));
	for (const e of add) byId.set(e.id, e);
	return [...byId.values()].sort((a, b) => a.id - b.id).slice(-MAX_LINES);
}

/** Item flag name: progression > useful > trap > filler. */
export function itemKind(
	flags = 0,
): "progression" | "useful" | "trap" | "filler" {
	if (flags & 1) return "progression";
	if (flags & 2) return "useful";
	if (flags & 4) return "trap";
	return "filler";
}

const ITEM_CLASS = {
	progression: "text-violet-700",
	useful: "text-blue-700",
	trap: "text-red-600",
	filler: "text-cyan-700",
};

const ITEM_LABEL = {
	progression: m.chat_item_progression,
	useful: m.chat_item_useful,
	trap: m.chat_item_trap,
	filler: m.chat_item_filler,
};

/** Tailwind classes for a part; every colour is ≥ 4.5:1 on white. */
export function partClass(p: ChatPart): string {
	switch (p.kind) {
		case "player":
			return p.mine ? "font-medium text-fuchsia-700" : "text-amber-700";
		case "item":
			return `font-medium ${ITEM_CLASS[itemKind(p.flags)]}`;
		case "location":
			return "text-emerald-700";
		case "entrance":
			return "text-sky-700";
		case "hint_status":
			return "font-medium italic text-neutral-700";
		default:
			return "";
	}
}

function Part({ p }: { p: ChatPart }) {
	if (p.kind === "text") return p.text;
	if (p.kind !== "item") return <span className={partClass(p)}>{p.text}</span>;
	const label = ITEM_LABEL[itemKind(p.flags)]();
	return (
		<span className={partClass(p)} title={label}>
			{p.text}
			<span className="sr-only"> ({label})</span>
		</span>
	);
}

/** Within this many px of the end counts as "at the bottom". */
const STICK_PX = 24;

export function ChatPanel({
	overview: o,
	now,
}: {
	overview: Overview;
	now: number;
}) {
	const [lines, setLines] = useState<ChatEntry[]>([]);
	const logRef = useRef<HTMLDivElement>(null);
	const atBottom = useRef(true);
	const roomId = o.room_id;

	// Ids restart per runner: start over whenever the room changes.
	// biome-ignore lint/correctness/useExhaustiveDependencies: reload per room.
	useEffect(() => {
		setLines([]);
		atBottom.current = true;
		let live = true;
		const add = (e: ChatEntry[]) => live && setLines((p) => mergeChat(p, e));
		const unlisten = onChat(add);
		getChat().then(add, () => {});
		return () => {
			live = false;
			unlisten.then((f) => f());
		};
	}, [roomId]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: re-run on new lines.
	useLayoutEffect(() => {
		const el = logRef.current;
		if (el && atBottom.current) el.scrollTop = el.scrollHeight;
	}, [lines]);

	const locale = getLocale();
	const time = new Intl.DateTimeFormat(locale, { timeStyle: "short" });
	const full = new Intl.DateTimeFormat(locale, {
		dateStyle: "medium",
		timeStyle: "medium",
	});
	const slot = o.slots.find((s) => s.name === o.chat_slot);

	return (
		<section
			aria-labelledby="chat-heading"
			className="flex h-96 min-w-0 flex-col rounded border border-neutral-300 bg-white min-[1100px]:sticky min-[1100px]:top-4 min-[1100px]:h-[calc(100vh-10rem)] min-[1100px]:min-h-80"
		>
			<div className="border-b border-neutral-300 px-3 py-2">
				<h3 id="chat-heading" className="font-semibold">
					{m.chat_heading()}
				</h3>
				{o.chat_slot && (
					<p className="truncate text-xs text-neutral-600">
						{o.chat_slot}
						{slot && ` · ${stateText(slot.state, now)}`}
					</p>
				)}
			</div>
			{o.chat_slot === null ? (
				<p className="p-3 text-sm text-neutral-600">{m.chat_unavailable()}</p>
			) : (
				<div
					ref={logRef}
					role="log"
					aria-live="polite"
					aria-labelledby="chat-heading"
					// biome-ignore lint/a11y/noNoninteractiveTabindex: a scrollable log must be keyboard-scrollable.
					tabIndex={0}
					onScroll={(e) => {
						const el = e.currentTarget;
						atBottom.current =
							el.scrollHeight - el.scrollTop - el.clientHeight <= STICK_PX;
					}}
					className="min-h-0 flex-1 overflow-y-auto px-3 py-2 text-sm"
				>
					{lines.length === 0 ? (
						<p className="text-neutral-600">{m.chat_empty()}</p>
					) : (
						<ul>
							{lines.map((e) => (
								<li
									key={e.id}
									data-kind={e.line.kind}
									className="break-words py-0.5"
								>
									<time
										dateTime={new Date(e.time).toISOString()}
										title={full.format(e.time)}
										className="mr-1.5 text-xs tabular-nums text-neutral-500"
									>
										{time.format(e.time)}
									</time>
									{e.line.parts.map((p, i) => (
										// Parts never reorder within a line.
										// biome-ignore lint/suspicious/noArrayIndexKey: see above.
										<Part key={i} p={p} />
									))}
								</li>
							))}
						</ul>
					)}
				</div>
			)}
		</section>
	);
}
