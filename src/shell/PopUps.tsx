import { X } from "lucide-react";
import { useEffect, useEffectEvent, useId, useRef, useState } from "react";
import type { RoomNote } from "../ipc.ts";
import { takeNew, useNotes } from "../notes.ts";
import { m } from "../paraglide/messages.js";
import { useKeptFocus } from "../ui.tsx";
import { NoteLink } from "./NotesPanel.tsx";

const MAX_SHOWN = 3;
/** How long one shows, and how often it looks whether it is being used. */
const SHOWN_MS = 8000;
const STEP_MS = 250;
/** One about a password left in the keyring, which the page says nowhere else, stays until closed. */
const stays = (note: RoomNote) => note.kind === "keyring";

function PopUp(props: {
	note: RoomNote;
	/** Whether the pointer or the focus is on any of them. */
	held: () => boolean;
	onEnd: () => void;
	onOpen: () => void;
	onClose: () => void;
}) {
	const { note } = props;
	const id = useId();
	const held = useEffectEvent(props.held);
	const onEnd = useEffectEvent(props.onEnd);
	const ends = !stays(note);
	useEffect(() => {
		if (!ends) return;
		let left = SHOWN_MS;
		const timer = setInterval(() => {
			// Once let go, it has its whole time again.
			left = held() ? SHOWN_MS : left - STEP_MS;
			if (left <= 0) onEnd();
		}, STEP_MS);
		return () => clearInterval(timer);
	}, [ends]);
	return (
		// biome-ignore lint/a11y/useSemanticElements: a fieldset is for a form.
		<div
			role="group"
			aria-labelledby={`${id}-title`}
			onKeyDown={(e) => {
				if (e.key === "Escape") props.onClose();
				// Held down, Enter is still the one that closed the one before.
				if (e.key === "Enter" && e.repeat) e.preventDefault();
			}}
			className="flex items-center gap-2 rounded-xl border border-line bg-panel py-3 pr-2 pl-4"
		>
			<p
				className={`min-w-0 flex-1 leading-5 wrap-anywhere whitespace-pre-line ${ends ? "line-clamp-3" : ""}`}
			>
				<strong id={`${id}-title`}>{note.title}</strong>
				{note.body && `\n${note.body}`}
			</p>
			<NoteLink
				note={note}
				id={`${id}-open`}
				aria-labelledby={`${id}-open ${id}-title`}
				onClick={props.onOpen}
				className="flex min-h-10 items-center rounded-lg px-2 font-bold text-accent hover:underline"
			>
				{m.rooms_open()}
			</NoteLink>
			<button
				type="button"
				id={`${id}-close`}
				aria-label={m.shortcuts_close()}
				aria-labelledby={`${id}-close ${id}-title`}
				onClick={props.onClose}
				className="grid size-10 shrink-0 place-items-center rounded-lg text-dim hover:bg-raised hover:text-ink"
			>
				<X aria-hidden size={16} />
			</button>
		</div>
	);
}

/** The notifications that just came in, in the corner of the page's column. They never take the
 * focus. */
export function PopUps(props: {
	/** Switched off. */
	off: boolean;
	/** The notification center is open, which lists them: none shows. */
	listed: boolean;
	onRead: (notes: RoomNote[]) => void;
	/** Gives the focus to the page's column. */
	onLeave: () => void;
}) {
	const { off, listed } = props;
	const { entries } = useNotes();
	const [ids, setIds] = useState<number[]>([]);
	const live = entries.filter((n) => !off && ids.includes(n.id) && !n.read);
	const passing = live.filter((n) => !stays(n) && !listed).slice(0, MAX_SHOWN);
	const kept = live.filter((n) => stays(n) || passing.includes(n));
	// Gone for good: read, pushed out, or of the room you left.
	if (kept.length < ids.length) setIds(kept.map((n) => n.id));
	const notes = listed ? [] : kept;

	useEffect(() => {
		// Taken even when they can't show, so that they don't later.
		const taken = entries
			.filter(takeNew)
			.filter((n) => !off && (stays(n) || (!listed && !document.hidden)))
			.map((n) => n.id);
		if (taken.length) setIds((ids) => [...ids, ...taken]);
	}, [entries, off, listed]);

	const box = useRef<HTMLDivElement>(null);
	const keepFocus = useKeptFocus(box, props.onLeave);
	return (
		// biome-ignore lint/a11y/noStaticElementInteractions: only keeps the focus where it is.
		<div
			ref={box}
			data-pop-ups
			// There before the first one: a region that comes with its text isn't announced.
			aria-live="polite"
			// A click takes no focus: you may be typing in the chat, and it would hold the others.
			onMouseDown={(e) => e.preventDefault()}
			{...keepFocus}
			// Those that stay can be many: they scroll, under the top bar.
			className="absolute inset-x-4 bottom-4 ml-auto flex max-h-[calc(100%-5.25rem)] max-w-100 flex-col gap-2 overflow-y-auto drop-shadow-2xl"
		>
			{notes.map((n) => (
				<PopUp
					key={n.id}
					note={n}
					held={() => !!box.current?.matches(":hover, :focus-within")}
					onEnd={() => setIds((ids) => ids.filter((id) => id !== n.id))}
					onOpen={() => {
						// Not to the next one.
						props.onLeave();
						props.onRead([n]);
					}}
					onClose={() => props.onRead([n])}
				/>
			))}
		</div>
	);
}
