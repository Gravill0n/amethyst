import { SendHorizontal } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
	type ChatEntry,
	type ChatPart,
	getChat,
	type Overview,
	onChat,
	type SayError,
	sendChat,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { stateText } from "./room.tsx";

const MAX_LINES = 500;
const MAX_SAY = 2000;

/** Like Rust's `say` check: null to skip an empty message, else the trimmed text or Invalid. */
export function checkSay(
	text: string,
): { ok: true; text: string } | { ok: false; error: SayError } | null {
	const t = text.trim();
	if (!t) return null;
	// `\p{Cc}` is what Rust `char::is_control` tests.
	if (/\p{Cc}/u.test(t) || [...t].length > MAX_SAY)
		return { ok: false, error: "Invalid" };
	return { ok: true, text: t };
}

/** `prev` plus `add`, one entry per id, oldest first, the newest 500. */
export function mergeChat(prev: ChatEntry[], add: ChatEntry[]): ChatEntry[] {
	const byId = new Map(prev.map((e) => [e.id, e]));
	for (const e of add) byId.set(e.id, e);
	return [...byId.values()].sort((a, b) => a.id - b.id).slice(-MAX_LINES);
}

/**
 * Feeds `add` runner `runner`'s chat: listens first, then loads the buffer, so no line is lost in
 * between (`mergeChat` dedupes the overlap). Returns the cleanup, safe before listening started.
 */
export function followChat(
	runner: number,
	add: (lines: ChatEntry[]) => void,
): () => void {
	let live = true;
	let off: (() => void) | undefined;
	const push = (lines: ChatEntry[]) => live && add(lines);
	onChat((e) => e.runner === runner && push(e.lines))
		.then((f) => {
			if (!live) return f();
			off = f;
			return getChat().then(push);
		})
		.catch(() => {});
	return () => {
		live = false;
		off?.();
	};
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

export function Part({ p }: { p: ChatPart }) {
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

const SAY_ERROR: Record<SayError, (p: { slot: string }) => string> = {
	NotConnected: m.chat_error_not_connected,
	Invalid: () => m.chat_error_invalid(),
};

function ChatInput(props: {
	slot: string;
	connected: boolean;
	onSent: () => void;
}) {
	const [text, setText] = useState("");
	const [error, setError] = useState<SayError | null>(null);
	const busy = useRef(false);
	const [sending, setSending] = useState(false);

	async function submit(e: React.FormEvent) {
		e.preventDefault();
		if (busy.current) return;
		const check = checkSay(text);
		if (!check) return;
		if (!check.ok) return setError(check.error);
		busy.current = true;
		setSending(true);
		try {
			const res = await sendChat(check.text);
			if (res.ok) {
				setText("");
				setError(null);
				props.onSent();
			} else setError(res.error);
		} catch {
			setError("NotConnected");
		} finally {
			busy.current = false;
			setSending(false);
		}
	}

	const note = !props.connected
		? m.chat_disabled({ slot: props.slot })
		: error && SAY_ERROR[error]({ slot: props.slot });

	return (
		<form onSubmit={submit} className="border-t border-neutral-300 p-2">
			<label htmlFor="chat-input" className="sr-only">
				{m.chat_input_label({ slot: props.slot })}
			</label>
			<div className="flex gap-2">
				<input
					id="chat-input"
					type="text"
					autoComplete="off"
					maxLength={MAX_SAY}
					value={text}
					disabled={!props.connected}
					aria-describedby="chat-note"
					aria-invalid={error !== null}
					placeholder={m.chat_input_placeholder()}
					onChange={(e) => {
						setText(e.target.value);
						setError(null);
					}}
					className="min-w-0 flex-1 rounded border border-neutral-300 px-2 py-1 text-sm placeholder:text-neutral-500 disabled:bg-neutral-100"
				/>
				<button
					type="submit"
					disabled={!props.connected || sending}
					aria-label={m.chat_send()}
					title={m.chat_send()}
					className="rounded border border-neutral-300 px-2 hover:bg-neutral-100 disabled:opacity-50"
				>
					<SendHorizontal aria-hidden size={16} />
				</button>
			</div>
			<p
				id="chat-note"
				aria-live="polite"
				className={`text-xs ${props.connected ? "text-red-700" : "text-neutral-600"} empty:hidden mt-1`}
			>
				{note}
			</p>
		</form>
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
	const runner = o.runner;

	// Ids restart per runner: start over whenever it changes (another room, or a restart).
	useEffect(() => {
		setLines([]);
		atBottom.current = true;
		return followChat(runner, (e) => setLines((p) => mergeChat(p, e)));
	}, [runner]);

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
				<>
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
					<ChatInput
						slot={o.chat_slot}
						connected={slot?.state.kind === "Connected"}
						onSent={() => {
							atBottom.current = true;
							const el = logRef.current;
							if (el) el.scrollTop = el.scrollHeight;
						}}
					/>
				</>
			)}
		</section>
	);
}
