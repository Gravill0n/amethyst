import { useEffect, useId, useMemo, useRef, useState } from "react";
import {
	getHintNames,
	type HintError,
	type HintKind,
	type HintNames,
	requestHint,
	type SlotRow,
} from "../ipc.ts";
import { fold } from "../jump.ts";
import { neverConnected } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { useShortcut } from "../shortcuts.ts";
import { modal, primary, secondary } from "./room-form.tsx";

/** Why sending is blocked, in the order the form explains it; null when the request can go. `names`
 * is the slot's autocomplete list (undefined while loading); only an exact entry is sent. */
export function hintBlock(
	row: SlotRow | undefined,
	names: string[] | undefined,
	target: string,
): HintError | null {
	if (!row?.mine) return "UnknownSlot";
	if (row.state.kind !== "Connected") return "NotConnected";
	if ((row.hint_points ?? 0) < (row.hint_cost ?? 0)) return "NotEnoughPoints";
	if (!names?.includes(target)) return "UnknownName";
	return null;
}

const HINT_ERROR: Record<
	HintError,
	(p: { slot: string; kind: HintKind }) => string
> = {
	UnknownSlot: () => m.hints_request_unknown_slot(),
	NotConnected: m.hints_request_not_connected,
	UnknownName: ({ kind }) =>
		kind === "Location"
			? m.hints_request_unknown_location()
			: m.hints_request_unknown_item(),
	NotEnoughPoints: m.hints_request_not_enough_points,
};

const label = "text-sm text-dim";
const field =
	"h-11 w-full min-w-0 rounded-lg border border-line bg-deep px-3 disabled:opacity-50";

/** What the form starts filled in with; an empty name for nothing in particular. */
export type Asked = { kind: HintKind; name: string };

/** How many names are suggested. */
const SUGGESTED = 8;

/** The names with what is typed in them, those that start with it first. None once it is one of them. */
export function suggest(names: string[], typed: string): string[] {
	const query = fold(typed.trim());
	if (!query || names.includes(typed)) return [];
	const starts: string[] = [];
	const others: string[] = [];
	for (const n of names) {
		const at = fold(n).indexOf(query);
		if (at === 0) starts.push(n);
		else if (at > 0 && others.length < SUGGESTED) others.push(n);
		if (starts.length === SUGGESTED) break;
	}
	return [...starts, ...others].slice(0, SUGGESTED);
}

/** Asks the server for a hint on the slot's own connection (not the chat slot's). */
export function RequestHint(props: {
	/** Yours. In a dialog, the only one it is for. */
	slots: SlotRow[];
	dialog?: { asked: Asked; onClose: () => void };
}) {
	const { slots, dialog } = props;
	const ids = useId();
	const [form, setForm] = useState({
		slot: dialog ? slots[0].name : "",
		kind: dialog?.asked.kind ?? "Item",
		target: dialog?.asked.name ?? "",
	});
	const { slot, kind, target } = form;
	const [names, setNames] = useState<HintNames | null>(null);
	/** The backend's answer to the last request, which can come after you chose something else. */
	const [result, setResult] = useState<{
		sent: typeof form;
		error: HintError | null;
	} | null>(null);
	const [sending, setSending] = useState(false);
	const row = slots.find((s) => s.name === slot);

	useEffect(() => {
		setNames(null);
		if (!slot) return;
		let current = true;
		getHintNames(slot)
			.then((n) => current && setNames(n ?? { items: [], locations: [] }))
			.catch(() => current && setNames({ items: [], locations: [] }));
		return () => {
			current = false;
		};
	}, [slot]);

	const list = kind === "Location" ? names?.locations : names?.items;
	const suggested = useMemo(() => suggest(list ?? [], target), [list, target]);
	const input = useRef<HTMLInputElement>(null);
	const suggestions = useRef<HTMLUListElement>(null);
	const block = row ? hintBlock(row, list, target) : null;
	const blocked = !row || block !== null || sending;

	function change(to: Partial<typeof form>) {
		setForm((f) => ({ ...f, ...to }));
		setResult(null);
	}

	async function submit(e: React.FormEvent) {
		e.preventDefault();
		// A second click or Enter sees what the first one did: React draws between two events. Once
		// sent, the name is gone together with `sending`.
		if (blocked) return;
		setSending(true);
		setResult(null);
		try {
			const res = await requestHint(row.name, kind, target);
			// Not what you typed since.
			if (res.ok) setForm((f) => (f === form ? { ...f, target: "" } : f));
			setResult({ sent: form, error: res.ok ? null : res.error });
		} catch {
			setResult({ sent: form, error: "NotConnected" });
		} finally {
			setSending(false);
		}
	}

	/** Up and Down go through the name and its suggestions. */
	function onKeyDown(e: React.KeyboardEvent) {
		const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
		const places: (Element | null)[] = [
			input.current,
			...(suggestions.current?.querySelectorAll("button") ?? []),
		];
		const at = places.indexOf(e.target as Element);
		// Held since it took a suggestion, Enter must not send.
		if (e.key === "Enter" && e.repeat && at === 0) e.preventDefault();
		if (!step || at < 0) return;
		e.preventDefault();
		(places[at + step] as HTMLElement | undefined)?.focus();
	}

	// Typing an unknown name blocks quietly until there is text; the other reasons always show.
	const reason =
		block && !(block === "UnknownName" && (!target || !names))
			? HINT_ERROR[block]({ slot, kind })
			: null;
	const answer =
		result &&
		(result.error
			? HINT_ERROR[result.error](result.sent)
			: m.hints_request_sent(result.sent));
	/** The answer isn't about what is chosen now: `reason` doesn't take its place. */
	const late = result?.sent.slot !== slot || result.sent.kind !== kind;

	return (
		<form
			onSubmit={submit}
			onKeyDown={onKeyDown}
			aria-label={dialog ? undefined : m.hints_request_heading()}
			className={`flex flex-wrap items-end gap-3 ${dialog ? "mt-4" : "rounded-[10px] bg-panel px-4 pt-3.5 pb-4"}`}
		>
			{!dialog && (
				<div className="flex min-w-0 flex-[0_1_170px] flex-col gap-1.5">
					<label htmlFor={`${ids}-slot`} className={label}>
						{m.hints_request_slot()}
					</label>
					<select
						id={`${ids}-slot`}
						className={field}
						value={slot}
						onChange={(e) => {
							change({ slot: e.target.value, target: "" });
						}}
					>
						<option value="">{m.hints_request_choose_slot()}</option>
						{slots.map((s) => {
							const off = s.state.kind !== "Connected";
							return (
								<option key={s.name} value={s.name} disabled={off}>
									{off
										? m.hints_request_slot_offline({ slot: s.name })
										: s.name}
								</option>
							);
						})}
					</select>
				</div>
			)}
			<div className="flex flex-none flex-col gap-1.5">
				<label htmlFor={`${ids}-kind`} className={label}>
					{m.hints_request_kind()}
				</label>
				<select
					id={`${ids}-kind`}
					className={field}
					value={kind}
					onChange={(e) => {
						change({ kind: e.target.value as HintKind, target: "" });
					}}
				>
					<option value="Item">{m.hints_request_item()}</option>
					<option value="Location">{m.hints_request_location()}</option>
				</select>
			</div>
			<div className="flex min-w-0 flex-[1_1_180px] flex-col gap-1.5">
				<div className={`flex justify-between gap-2 ${label}`}>
					<label htmlFor={`${ids}-name`}>{m.hints_request_name()}</label>
					{row && !neverConnected(row) && (
						<span id={`${ids}-cost`}>
							{m.slot_hints_points({
								points: row.hint_points ?? 0,
								cost: row.hint_cost ?? 0,
							})}
						</span>
					)}
				</div>
				<input
					id={`${ids}-name`}
					className={field}
					ref={input}
					autoComplete="off"
					placeholder={
						kind === "Location"
							? m.hints_request_type_location()
							: m.hints_request_type_item()
					}
					disabled={!row}
					value={target}
					aria-invalid={reason !== null && block === "UnknownName"}
					aria-describedby={`${ids}-cost ${ids}-note`}
					onChange={(e) => {
						change({ target: e.target.value });
					}}
				/>
			</div>
			{/* Not a `<datalist>`: WebKitGTK shows one in a window of its own, which it fills again with
			    every name of the game at each letter. */}
			{suggested.length > 0 && (
				<ul
					ref={suggestions}
					aria-label={m.hints_request_suggestions()}
					className={`basis-full overflow-hidden rounded-lg border border-line bg-deep ${dialog ? "" : "order-last"}`}
				>
					{suggested.map((n) => (
						<li key={n}>
							<button
								type="button"
								onClick={() => {
									change({ target: n });
									input.current?.focus();
								}}
								className="w-full px-3 py-1.5 text-left wrap-anywhere -outline-offset-2 hover:bg-raised focus:bg-raised"
							>
								{n}
							</button>
						</li>
					))}
				</ul>
			)}
			{/* In a dialog its room is kept, so that the buttons don't move under the pointer. */}
			<p
				id={`${ids}-note`}
				role="status"
				className={`basis-full wrap-anywhere text-danger ${dialog ? "min-h-11" : "order-last empty:absolute"}`}
			>
				{answer && (late || !reason) && (
					<span className={`block ${result.error ? "" : "text-ok"}`}>
						{answer}
					</span>
				)}
				{reason}
			</p>
			<div
				className={dialog ? "flex basis-full justify-end gap-2" : "contents"}
			>
				{dialog && (
					<button type="button" onClick={dialog.onClose} className={secondary}>
						{m.shortcuts_close()}
					</button>
				)}
				<button
					type="submit"
					// Keeps the focus.
					aria-disabled={blocked}
					aria-describedby={`${ids}-note`}
					// The rest of a double click: on this button, or on a check's one that was in its place.
					onClick={(e) => e.detail > 1 && e.preventDefault()}
					className={`${primary} aria-disabled:cursor-not-allowed aria-disabled:opacity-50`}
				>
					{m.hints_request_send()}
				</button>
			</div>
		</form>
	);
}

export const ANYTHING: Asked = { kind: "Item", name: "" };

/** The form in a dialog, for one game. It is open while `asked` isn't null. Alt+R opens it too. */
export function RequestHintDialog(props: {
	slot: SlotRow;
	asked: Asked | null;
	onAsk: (asked: Asked | null) => void;
}) {
	const { slot, asked, onAsk } = props;
	const dialog = useRef<HTMLDialogElement>(null);
	const title = useRef<HTMLHeadingElement>(null);
	useShortcut("request", () => onAsk(ANYTHING));

	useEffect(() => {
		if (!asked) return;
		dialog.current?.showModal();
		// Filled in, not on a field: there the Enter that opened it, held or pressed twice, would send.
		if (asked.name) title.current?.focus();
		else dialog.current?.querySelector("input")?.focus();
	}, [asked]);

	return (
		<dialog
			ref={dialog}
			aria-labelledby="request-title"
			onClose={() => onAsk(null)}
			className={modal}
		>
			<h2
				ref={title}
				id="request-title"
				tabIndex={-1}
				className="text-xl wrap-anywhere outline-none"
			>
				{m.hints_request_for({ name: slot.name })}
			</h2>
			{asked && (
				<RequestHint
					slots={[slot]}
					dialog={{ asked, onClose: () => dialog.current?.close() }}
				/>
			)}
		</dialog>
	);
}
