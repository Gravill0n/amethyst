import { SendHorizontal } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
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
import { useShortcut } from "../shortcuts.ts";
import { Kbd } from "../ui.tsx";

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
 * between. A line that came by event meanwhile may have changed since the buffer was read: the event's
 * is kept. Returns the cleanup, safe before listening started.
 */
export function followChat(
	runner: number,
	add: (lines: ChatEntry[]) => void,
): () => void {
	let live = true;
	let off: (() => void) | undefined;
	let early: Set<number> | undefined = new Set();
	onChat((e) => {
		if (!live || e.runner !== runner) return;
		for (const l of e.lines) early?.add(l.id);
		add(e.lines);
	})
		.then((f) => {
			if (!live) return f();
			off = f;
			return getChat().then((lines) => {
				if (live) add(lines.filter((l) => !early?.has(l.id)));
				early = undefined;
			});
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
	progression: "text-progression",
	useful: "text-useful",
	trap: "text-danger",
	filler: "text-filler",
};

const ITEM_LABEL = {
	progression: m.chat_item_progression,
	useful: m.chat_item_useful,
	trap: m.chat_item_trap,
	filler: m.chat_item_filler,
};

/** Tailwind classes for a part. */
export function partClass(p: ChatPart): string {
	switch (p.kind) {
		case "player":
			return `font-semibold ${p.mine ? "text-mine" : "text-other"}`;
		case "item":
			return `font-semibold ${ITEM_CLASS[itemKind(p.flags)]}`;
		case "location":
		case "entrance": // a place too
			return "text-location";
		case "hint_status":
			return "font-medium italic text-dim";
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
	const input = useRef<HTMLInputElement>(null);
	// Does nothing on "Add a room", where the chat is hidden.
	useShortcut("chat", () => input.current?.focus());

	async function submit(e: React.FormEvent) {
		e.preventDefault();
		if (busy.current || !props.connected) return;
		const check = checkSay(text);
		if (!check) return;
		if (!check.ok) return setError(check.error);
		busy.current = true;
		setSending(true);
		try {
			const res = await sendChat(props.slot, check.text);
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
		<form
			onSubmit={submit}
			className="flex flex-col gap-2 border-t border-line px-4.5 pt-3.5 pb-4.5"
		>
			<label
				htmlFor="chat-input"
				className="flex items-start justify-between gap-2 text-sm text-dim"
			>
				<span className="min-w-0">
					{m.chat_send_as()}{" "}
					<span className="font-semibold wrap-anywhere text-mine">
						{props.slot}
					</span>
				</span>{" "}
				<Kbd id="chat" />
			</label>
			<div className="flex gap-2">
				<input
					ref={input}
					id="chat-input"
					type="text"
					autoComplete="off"
					maxLength={MAX_SAY}
					value={text}
					// Not `disabled`, which drops the focus: a connection can be lost while you type, and the
					// rest would go to the page and its shortcuts.
					readOnly={!props.connected}
					aria-disabled={!props.connected}
					aria-describedby="chat-note"
					aria-invalid={error !== null}
					placeholder={m.chat_input_placeholder()}
					onChange={(e) => {
						setText(e.target.value);
						setError(null);
					}}
					className="h-11 min-w-0 flex-1 rounded-lg border border-line bg-deep px-3 aria-disabled:bg-raised"
				/>
				<button
					type="submit"
					aria-disabled={!props.connected || sending}
					aria-label={m.chat_send()}
					title={m.chat_send()}
					className="grid size-11 shrink-0 place-items-center rounded-lg bg-accent text-deep hover:bg-accent/90 aria-disabled:opacity-50"
				>
					<SendHorizontal aria-hidden size={18} />
				</button>
			</div>
			<p
				id="chat-note"
				aria-live="polite"
				className={`text-[13px] leading-4.25 ${props.connected ? "text-danger" : "text-dim"} empty:hidden`}
			>
				{note}
			</p>
		</form>
	);
}

/** Memoised: up to 500 lines, and the room's overview changes several times a second. */
const Lines = memo(function Lines({ lines }: { lines: ChatEntry[] }) {
	const locale = getLocale();
	const time = new Intl.DateTimeFormat(locale, {
		hour: "2-digit",
		minute: "2-digit",
		hourCycle: "h23",
	});
	const full = new Intl.DateTimeFormat(locale, {
		dateStyle: "medium",
		timeStyle: "medium",
	});
	return (
		<ul className="mt-auto flex flex-col gap-2.5">
			{lines.map((e) => (
				<li key={e.id} data-kind={e.line.kind} className="flex gap-2.5">
					<time
						dateTime={new Date(e.time).toISOString()}
						title={full.format(e.time)}
						className="w-9.5 shrink-0 text-[13px] tabular-nums text-dim"
					>
						{time.format(e.time)}
					</time>
					<span className="min-w-0 wrap-anywhere">
						{e.line.parts.map((p, i) => (
							// Parts never reorder within a line.
							// biome-ignore lint/suspicious/noArrayIndexKey: see above.
							<Part key={i} p={p} />
						))}
					</span>
				</li>
			))}
		</ul>
	);
});

/** Within this many px of the end counts as "at the bottom". */
const STICK_PX = 24;

export function ChatPanel({ overview: o }: { overview: Overview }) {
	const [lines, setLines] = useState<ChatEntry[]>([]);
	const logRef = useRef<HTMLDivElement>(null);
	const atBottom = useRef(true);
	const runner = o.runner;

	// Ids restart per runner: start over after a restart.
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

	const slot = o.slots.find((s) => s.name === o.chat_slot);

	return (
		<section
			aria-labelledby="chat-heading"
			className="flex w-84 flex-col bg-panel"
		>
			<h2 id="chat-heading" className="px-4.5 pt-4.5 pb-3 text-lg">
				{m.chat_heading()}
			</h2>
			{o.chat_slot === null ? (
				<p className="px-4.5 text-dim">{m.chat_unavailable()}</p>
			) : (
				<>
					<div
						ref={logRef}
						role="log"
						aria-live="polite"
						aria-labelledby="chat-heading"
						// Not restored by the router: see Shell.
						data-scroll-restoration-id="shell"
						// biome-ignore lint/a11y/noNoninteractiveTabindex: a scrollable log must be keyboard-scrollable.
						tabIndex={0}
						onScroll={(e) => {
							const el = e.currentTarget;
							atBottom.current =
								el.scrollHeight - el.scrollTop - el.clientHeight <= STICK_PX;
						}}
						className="relative flex min-h-0 flex-1 flex-col overflow-y-auto px-4.5 pt-2 pb-3.5 text-[15px] leading-5.25 -outline-offset-2"
					>
						{lines.length === 0 ? (
							<p className="mt-auto text-dim">{m.chat_empty()}</p>
						) : (
							<Lines lines={lines} />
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
