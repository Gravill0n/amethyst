import { Link, type LinkComponentProps } from "@tanstack/react-router";
import {
	Flag,
	KeyRound,
	Lightbulb,
	LockOpen,
	type LucideIcon,
} from "lucide-react";
import { useEffect, useId, useRef } from "react";
import type { RoomNote } from "../ipc.ts";
import { useOverview } from "../live.ts";
import { SystemSwitch } from "../NotifySwitches.tsx";
import { useNotes } from "../notes.ts";
import { m } from "../paraglide/messages.js";
import { relativeTime, useNow } from "../routes/room.tsx";
import { Alert } from "../routes/room-form.tsx";
import { CloseButton, useKeptFocus } from "../ui.tsx";

const ICON: Record<RoomNote["kind"], [LucideIcon, string]> = {
	checks: [LockOpen, "text-ok"],
	hint: [Lightbulb, "text-other"],
	goal: [Flag, "text-accent"],
	keyring: [KeyRound, "text-warn"],
};

const row = "flex w-full gap-3 px-4.5 py-2.5";

/** A link to what `note` is about: its game while it is yours, else the overview. Nothing if it is
 * about no room. */
export function NoteLink(
	props: { note: RoomNote } & Pick<
		LinkComponentProps<"a">,
		"id" | "aria-labelledby" | "onClick" | "className" | "children"
	>,
) {
	const { note, ...link } = props;
	const o = useOverview();
	if (note.room === null) return null;
	const slot = o?.slots.find((s) => s.mine && s.name === note.slot)?.name;
	return slot === undefined ? (
		<Link to="/room/$id" params={{ id: note.room }} {...link} />
	) : (
		<Link
			to="/room/$id/slot/$slot"
			params={{ id: note.room, slot }}
			{...link}
		/>
	);
}

function Note(props: {
	note: RoomNote;
	now: number;
	/** Once it was opened: marks it as read and leaves for its page. */
	onOpen: () => void;
	onRead: () => void;
}) {
	const { note } = props;
	const id = useId();
	const [Icon, colour] = ICON[note.kind];
	const content = (
		<>
			<Icon aria-hidden size={18} className={`mt-0.5 shrink-0 ${colour}`} />
			<span className="min-w-0 flex-1 leading-5 wrap-anywhere">
				<span
					id={`${id}-title`}
					className="block font-bold group-hover:underline"
				>
					{note.title}
				</span>{" "}
				{note.body && (
					<span className="block whitespace-pre-line text-dim">
						{note.body}
					</span>
				)}
			</span>{" "}
			<span className="shrink-0 text-[13px] leading-5 text-dim">
				{relativeTime(note.time, props.now)}
			</span>
		</>
	);
	// Nowhere to go: it is only read.
	if (note.room === null)
		return (
			<>
				<div className={row}>{content}</div>
				{!note.read && (
					<button
						type="button"
						id={`${id}-read`}
						aria-labelledby={`${id}-read ${id}-title`}
						onClick={props.onRead}
						className="mb-1.5 ml-10 min-h-10 rounded-lg px-2 text-accent hover:underline"
					>
						{m.notes_read_one()}
					</button>
				)}
			</>
		);
	return (
		<NoteLink
			note={note}
			onClick={props.onOpen}
			className={`group ${row} -outline-offset-2 hover:bg-raised/50`}
		>
			{content}
		</NoteLink>
	);
}

/** The last ones that couldn't be marked as read, and why. */
export type Failed = { ids: number[]; why: string };

function Notes(props: {
	failed: Failed | undefined;
	onRead: (notes: RoomNote[]) => void;
	onOpen: () => void;
	onClose: () => void;
}) {
	const { failed, onRead } = props;
	const { entries } = useNotes();
	const now = useNow();
	const id = useId();
	const box = useRef<HTMLDivElement>(null);
	const keepFocus = useKeptFocus(box);
	const unread = entries.filter((n) => !n.read);

	return (
		<div ref={box} className="flex min-h-0 flex-col" {...keepFocus}>
			<div className="flex shrink-0 items-center gap-3 px-4.5 py-2.5">
				<h2 id="notes-title" className="mr-auto text-lg">
					{m.settings_notify_heading()}
				</h2>
				{entries.length > 0 && (
					<button
						type="button"
						// Not `disabled`, which would lose the focus once they are read.
						aria-disabled={!unread.length}
						onClick={() => onRead(entries)}
						className="min-h-10 rounded-lg px-2 text-accent not-aria-disabled:hover:bg-raised aria-disabled:opacity-50"
					>
						{m.notes_read_all()}
					</button>
				)}
				<CloseButton onClick={props.onClose} />
			</div>
			{failed && unread.some((n) => failed.ids.includes(n.id)) && (
				<div className="shrink-0 px-4.5 pb-2">
					<Alert text={m.notes_read_failed({ error: failed.why })} />
				</div>
			)}
			<div className="min-h-0 overflow-y-auto pb-1.5">
				{!entries.length && (
					<p className="px-4.5 pb-3 text-dim">{m.notes_empty()}</p>
				)}
				{(
					[
						["new", m.notes_new(), unread],
						["earlier", m.notes_earlier(), entries.filter((n) => n.read)],
					] as const
				).map(
					([group, heading, notes]) =>
						notes.length > 0 && (
							<section key={group}>
								<h3
									id={`${id}-${group}`}
									className="px-4.5 pt-2 pb-1.5 font-sans text-sm font-normal text-dim"
								>
									{heading}
								</h3>
								<ul aria-labelledby={`${id}-${group}`}>
									{notes.map((n) => (
										<li key={n.id} className={n.read ? "" : "bg-raised"}>
											<Note
												note={n}
												now={now}
												onOpen={() => {
													props.onOpen();
													onRead([n]);
												}}
												onRead={() => onRead([n])}
											/>
										</li>
									))}
								</ul>
							</section>
						),
				)}
			</div>
			<div className="flex shrink-0 flex-wrap items-center gap-x-3 border-t border-line px-4.5 py-1.5">
				<label
					htmlFor={`${id}-system`}
					className="flex min-h-10 min-w-0 flex-1 items-center"
				>
					{m.notes_system()}
				</label>
				<SystemSwitch id={`${id}-system`} />
			</div>
		</div>
	);
}

/** The notification center: opened by the bell or its key, over the page but not over the chat. */
export function NotesPanel(props: {
	open: boolean;
	className: string;
	failed: Failed | undefined;
	onRead: (notes: RoomNote[]) => void;
	onClose: () => void;
	/** Gives the focus to the page's column. */
	onLeave: () => void;
}) {
	const { open } = props;
	const dialog = useRef<HTMLDialogElement>(null);
	useEffect(() => {
		if (!open) return;
		dialog.current?.showModal();
		// The newest one, rather than the first button.
		dialog.current?.querySelector<HTMLElement>("ul a, ul button")?.focus();
	}, [open]);
	return (
		<dialog
			ref={dialog}
			aria-labelledby="notes-title"
			// The event comes late: it can be open again by then.
			onClose={(e) => !e.currentTarget.open && props.onClose()}
			// On the dialog itself is outside: its content covers it. The default would take the focus
			// from what closing gives it back to.
			onMouseDown={(e) => {
				if (e.target !== e.currentTarget) return;
				e.preventDefault();
				e.currentTarget.close();
			}}
			// Held down, Enter is still the one that opened this, or that marked the entry before.
			onKeyDown={(e) => e.key === "Enter" && e.repeat && e.preventDefault()}
			className={`mt-18 mb-4 ml-auto max-h-[calc(100%-5.5rem)] w-105 flex-col overflow-hidden rounded-xl border border-line bg-panel leading-5.5 text-ink shadow-2xl backdrop:bg-transparent open:flex ${props.className}`}
		>
			{open && (
				<Notes
					failed={props.failed}
					onRead={props.onRead}
					onOpen={() => {
						dialog.current?.close();
						// Not back to what had it: this page can be the one already open.
						props.onLeave();
					}}
					onClose={() => dialog.current?.close()}
				/>
			)}
		</dialog>
	);
}
