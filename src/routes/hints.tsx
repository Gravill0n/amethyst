import { getRouteApi, Link } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState } from "react";
import {
	getHintNames,
	type HintError,
	type HintKind,
	type HintNames,
	type HintRow,
	type Overview,
	onOverview,
	requestHint,
	type SlotRow,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { Part } from "./chat-panel.tsx";

const route = getRouteApi("/room/$id/hints");

/** Whether one of your slots receives the item (for you) or holds it in its world (against you). */
export function hintMarks(h: HintRow, mine: Set<string>) {
	return { forYou: mine.has(h.receiving), againstYou: mine.has(h.finding) };
}

export type HintsSearch = {
	/** One of your slots: the hint's receiver or finder. */
	slot?: string;
	dir?: "for" | "against";
	/** Absent means unfound. */
	state?: "found" | "all";
};

/** The hints page's `?slot=&dir=&state=`; unknown values are dropped (defaults). Whether `slot`
 * is one of yours is checked by `filterHints`. */
export function validateHintsSearch(
	search: Record<string, unknown>,
): HintsSearch {
	const out: HintsSearch = {};
	if (typeof search.slot === "string" && search.slot) out.slot = search.slot;
	if (search.dir === "for" || search.dir === "against") out.dir = search.dir;
	if (search.state === "found" || search.state === "all")
		out.state = search.state;
	return out;
}

const isFound = (h: HintRow) => h.found || h.status === 40;

/** The hints the filters keep. A picked slot keeps hints it receives (for) or holds (against);
 * with all slots, a hint between two of yours matches both directions. A `slot` that is not one
 * of yours filters nothing. */
export function filterHints(
	hints: HintRow[],
	mine: Set<string>,
	search: HintsSearch,
): HintRow[] {
	const { dir, state } = search;
	const slot = search.slot && mine.has(search.slot) ? search.slot : null;
	return hints.filter((h) => {
		// With a slot picked, direction is relative to it; else to any of your slots.
		const { forYou, againstYou } = hintMarks(h, slot ? new Set([slot]) : mine);
		if (slot && !forYou && !againstYou) return false;
		if (dir === "for" && !forYou) return false;
		if (dir === "against" && !againstYou) return false;
		if (state === "all") return true;
		return isFound(h) === (state === "found");
	});
}

/** "Found", else "Not found · " and the HintStatus label (0 unspecified, 10 no priority, 20 avoid,
 * 30 priority). */
export function hintStatusLabel(h: HintRow): string {
	if (isFound(h)) return m.hints_status_found();
	return m.hints_not_found({
		status: STATUS_LABEL[h.status]?.() ?? m.hints_status_unspecified(),
	});
}

const STATUS_LABEL: Record<number, () => string> = {
	10: m.hints_status_no_priority,
	20: m.hints_status_avoid,
	30: m.hints_status_priority,
};

/** Why Send is blocked, in the order the form explains it; null when the request can go. `names`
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

/** Asks the server for a hint on the picked slot's own connection (not the chat slot's). */
function RequestHint({ slots }: { slots: SlotRow[] }) {
	const ids = useId();
	const [slot, setSlot] = useState("");
	const [names, setNames] = useState<HintNames | null>(null);
	const [kind, setKind] = useState<HintKind>("Item");
	const [target, setTarget] = useState("");
	// The backend's answer to the last Send: an error, or "sent".
	const [result, setResult] = useState<HintError | "sent" | null>(null);
	const busy = useRef(false);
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
	const block = row ? hintBlock(row, list, target) : null;

	async function submit(e: React.FormEvent) {
		e.preventDefault();
		if (busy.current || !row || block) return;
		busy.current = true;
		setSending(true);
		try {
			const res = await requestHint(row.name, kind, target);
			if (res.ok) {
				setTarget("");
				setResult("sent");
			} else setResult(res.error);
		} catch {
			setResult("NotConnected");
		} finally {
			busy.current = false;
			setSending(false);
		}
	}

	// Typing an unknown name blocks quietly until there is text; the other reasons always show.
	const reason =
		block && !(block === "UnknownName" && (!target || !names))
			? HINT_ERROR[block]({ slot, kind })
			: null;
	const note =
		reason ??
		(result === "sent"
			? m.hints_request_sent()
			: result && HINT_ERROR[result]({ slot, kind }));
	const field = "rounded border border-neutral-300 px-2 py-1.5";

	return (
		<form
			onSubmit={submit}
			aria-labelledby={`${ids}-title`}
			className="space-y-2 rounded border border-neutral-300 p-3 text-sm"
		>
			<h3 id={`${ids}-title`} className="font-semibold">
				{m.hints_request_heading()}
			</h3>
			<div className="flex flex-wrap items-end gap-3">
				<div className="flex flex-col gap-1">
					<label htmlFor={`${ids}-slot`}>{m.hints_request_slot()}</label>
					<select
						id={`${ids}-slot`}
						className={field}
						value={slot}
						onChange={(e) => {
							setSlot(e.target.value);
							setTarget("");
							setResult(null);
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
				<fieldset className="flex flex-col gap-1">
					<legend className="mb-1">{m.hints_request_kind()}</legend>
					<div className="flex gap-3 py-1.5">
						{(["Item", "Location"] as const).map((k) => (
							<label key={k} className="flex items-center gap-1">
								<input
									type="radio"
									name={`${ids}-kind`}
									value={k}
									checked={kind === k}
									onChange={() => {
										setKind(k);
										setTarget("");
										setResult(null);
									}}
								/>
								{k === "Location"
									? m.hints_request_location()
									: m.hints_request_item()}
							</label>
						))}
					</div>
				</fieldset>
				<div className="flex min-w-0 flex-col gap-1">
					<label htmlFor={`${ids}-item`}>
						{kind === "Location"
							? m.hints_request_location()
							: m.hints_request_item()}
					</label>
					<input
						id={`${ids}-item`}
						className={`${field} w-72 max-w-full`}
						list={`${ids}-names`}
						autoComplete="off"
						disabled={!row}
						value={target}
						aria-invalid={reason !== null && block === "UnknownName"}
						aria-describedby={`${ids}-note`}
						onChange={(e) => {
							setTarget(e.target.value);
							setResult(null);
						}}
					/>
					<datalist id={`${ids}-names`}>
						{list?.map((n) => (
							<option key={n} value={n} />
						))}
					</datalist>
				</div>
				<button
					type="submit"
					disabled={!row || block !== null || sending}
					className="rounded bg-neutral-800 px-3 py-1.5 text-white disabled:cursor-not-allowed disabled:opacity-50"
				>
					{m.hints_request_send()}
				</button>
			</div>
			{row && (
				<p>
					{m.hints_request_points({
						points: row.hint_points ?? 0,
						cost: row.hint_cost ?? 0,
					})}
				</p>
			)}
			<p
				id={`${ids}-note`}
				role="status"
				className={result === "sent" && !reason ? "" : "text-red-700"}
			>
				{note}
			</p>
		</form>
	);
}

function Mark({ text }: { text: string }) {
	return (
		<>
			{" "}
			<span className="ml-1.5 rounded bg-fuchsia-100 px-1.5 py-0.5 text-xs text-fuchsia-800">
				{text}
			</span>
		</>
	);
}

function Player({ name, mine }: { name: string; mine: boolean }) {
	return <Part p={{ kind: "player", text: name, mine }} />;
}

export function HintsPage() {
	const { id } = route.useParams();
	const loaded = route.useLoaderData();
	const search = route.useSearch();
	const navigate = route.useNavigate();
	const ids = useId();
	const [live, setLive] = useState<Overview | null>(null);
	// Events are newer than the loader's snapshot; ignore another room's.
	const o = live?.room_id === id ? live : loaded;

	useEffect(() => {
		const unlisten = onOverview(setLive);
		return () => {
			unlisten.then((f) => f());
		};
	}, []);

	const mySlots = o.slots.filter((s) => s.mine).map((s) => s.name);
	const mine = new Set(mySlots);
	const shown = filterHints(o.hints, mine, search);
	const th = "p-2 font-medium";
	// "" is the default of each select; it leaves the param out of the URL.
	const set = (key: keyof HintsSearch) => (value: string) =>
		navigate({
			search: (prev) => ({ ...prev, [key]: value || undefined }),
			replace: true,
		});
	const filters: {
		key: keyof HintsSearch;
		label: string;
		value: string;
		options: [string, string][];
	}[] = [
		{
			key: "slot",
			label: m.hints_filter_slot(),
			value: search.slot && mine.has(search.slot) ? search.slot : "",
			options: [
				["", m.hints_filter_all()],
				...mySlots.map((n): [string, string] => [n, n]),
			],
		},
		{
			key: "dir",
			label: m.hints_filter_dir(),
			value: search.dir ?? "",
			options: [
				["", m.hints_filter_all()],
				["for", m.hints_dir_for()],
				["against", m.hints_dir_against()],
			],
		},
		{
			key: "state",
			label: m.hints_filter_state(),
			value: search.state ?? "",
			options: [
				["", m.hints_state_unfound()],
				["found", m.hints_state_found()],
				["all", m.hints_filter_all()],
			],
		},
	];

	return (
		<main className="mx-auto max-w-screen-2xl space-y-4 p-4">
			<div className="flex flex-wrap items-center justify-between gap-2">
				<h2 className="text-xl font-semibold">{m.hints_heading()}</h2>
				<Link to="/room/$id" params={{ id }} className="text-sm underline">
					{m.slot_back()}
				</Link>
			</div>

			{o.slots.some((s) => s.mine) && (
				<RequestHint slots={o.slots.filter((s) => s.mine)} />
			)}

			{o.hints.length === 0 ? (
				<p role="status" className="p-2 text-sm text-neutral-600">
					{m.hints_empty()}
				</p>
			) : (
				<div className="flex flex-wrap items-end gap-3 text-sm">
					{filters.map((f) => (
						<div key={f.key} className="flex flex-col gap-1">
							<label htmlFor={`${ids}-${f.key}`}>{f.label}</label>
							<select
								id={`${ids}-${f.key}`}
								className="rounded border border-neutral-300 px-2 py-1.5"
								value={f.value}
								onChange={(e) => set(f.key)(e.target.value)}
							>
								{f.options.map(([value, label]) => (
									<option key={value} value={value}>
										{label}
									</option>
								))}
							</select>
						</div>
					))}
				</div>
			)}

			{o.hints.length === 0 ? null : shown.length === 0 ? (
				<p role="status" className="p-2 text-sm text-neutral-600">
					{m.hints_filter_empty()}
				</p>
			) : (
				<div className="overflow-x-auto">
					<table className="w-full text-left text-sm">
						<thead className="border-b border-neutral-300 text-neutral-600">
							<tr>
								<th scope="col" className={th}>
									{m.hints_col_receiving()}
								</th>
								<th scope="col" className={th}>
									{m.hints_col_item()}
								</th>
								<th scope="col" className={th}>
									{m.hints_col_finding()}
								</th>
								<th scope="col" className={th}>
									{m.hints_col_location()}
								</th>
								<th scope="col" className={th}>
									{m.hints_col_status()}
								</th>
							</tr>
						</thead>
						<tbody className="divide-y divide-neutral-200">
							{/* Already sorted unfound first (Overview.hints). */}
							{shown.map((h) => {
								const { forYou, againstYou } = hintMarks(h, mine);
								return (
									<tr
										key={`${h.receiving}|${h.finding}|${h.location}|${h.item}`}
									>
										<td className="p-2">
											<Player name={h.receiving} mine={forYou} />
											{forYou && <Mark text={m.hints_for_you()} />}
										</td>
										<td className="p-2">
											<Part
												p={{ kind: "item", text: h.item, flags: h.item_flags }}
											/>
										</td>
										<td className="p-2">
											<Player name={h.finding} mine={againstYou} />
											{againstYou && <Mark text={m.hints_against_you()} />}
										</td>
										<td className="p-2">
											<Part p={{ kind: "location", text: h.location }} />
											{h.entrance && " "}
											{h.entrance && (
												<span className="block text-xs text-sky-700">
													{m.hints_entrance({ entrance: h.entrance })}
												</span>
											)}
										</td>
										<td
											className={`p-2 ${h.found ? "text-neutral-500" : "font-medium"}`}
										>
											{hintStatusLabel(h)}
										</td>
									</tr>
								);
							})}
						</tbody>
					</table>
				</div>
			)}
		</main>
	);
}
