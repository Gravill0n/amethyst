import { getRouteApi, Link, useRouter } from "@tanstack/react-router";
import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import {
	type AccessibilityLevel,
	getHintNames,
	getSlot,
	listPacks,
	onOverview,
	type PackChoice,
	type PackInfo,
	type SlotDetail,
	setSlotGoal,
	setSlotMuted,
	setSlotPack,
} from "../ipc.ts";
import { logicCell } from "../overview.ts";
import { PackView } from "../pack/PackView.tsx";
import { m } from "../paraglide/messages.js";
import { loadOverview } from "./room.tsx";
import { input, primary, secondary } from "./room-form.tsx";

const route = getRouteApi("/room/$id/slot/$slot");

/** Opens room `id` (activating it if needed), then reads its slot; null if not one of yours. */
export async function loadSlot(
	id: string,
	slot: string,
): Promise<SlotDetail | null> {
	await loadOverview(id);
	return getSlot(slot);
}

export type SlotView = "tracker" | "details";

/** The slot page's `?view=`; absent or unknown means the default (`viewOf`). */
export function validateSlotSearch(search: Record<string, unknown>): {
	view?: SlotView;
} {
	return search.view === "tracker" || search.view === "details"
		? { view: search.view }
		: {};
}

/** The tab shown: the one in the URL, else Tracker for a slot with a pack and Details without. */
export function viewOf(view: SlotView | undefined, hasPack: boolean): SlotView {
	return view ?? (hasPack ? "tracker" : "details");
}

/** A missing location's badge; null without a level. `Cleared` never reaches a missing
 * location from Rust (engine.rs `Snapshot::locations`), so it gets none either. */
export function levelBadge(
	level: AccessibilityLevel | null,
): { text: string; tone: string } | null {
	switch (level) {
		case "Normal":
			return {
				text: m.slot_level_in_logic(),
				tone: "bg-emerald-100 text-emerald-800",
			};
		case "SequenceBreak":
			return {
				text: m.slot_level_sequence_break(),
				tone: "bg-amber-100 text-amber-800",
			};
		case "Inspect":
			return { text: m.slot_level_inspect(), tone: "bg-sky-100 text-sky-800" };
		case "None":
		case "Partial":
			return {
				text: m.slot_level_out_of_logic(),
				tone: "bg-neutral-100 text-neutral-700",
			};
		default:
			return null;
	}
}

// Like pack/mod.rs normalize_game_name: "Pokémon Emerald" matches "Pokemon Emerald".
const norm = (g: string) =>
	g.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** `packs` (catalog order) with the ones for `game` first, and the one `Auto` picks: the first
 * match, like pack/catalog.rs `for_game`. */
export function packsFor(
	packs: PackInfo[],
	game: string,
): { auto: PackInfo | null; sorted: PackInfo[] } {
	const g = norm(game);
	const matching = packs.filter((p) => norm(p.game_name) === g);
	const rest = packs.filter((p) => norm(p.game_name) !== g);
	return { auto: matching[0] ?? null, sorted: [...matching, ...rest] };
}

/** The pack choice a "Pack" select value and variant stand for. */
export function choiceOf(pack: string, variant: string): PackChoice {
	if (pack === "auto") return { kind: "Auto" };
	if (pack === "none") return { kind: "None" };
	return { kind: "Pack", detail: { uid: pack, variant } };
}

const badge = "rounded px-1.5 py-0.5 text-xs";
const noLogic = `${badge} bg-slate-100 text-slate-800`;

/** The "Pack" and "Variant" selects and their Save button; saving restarts the room. */
function PackChooser({
	slot,
	packs,
}: {
	slot: SlotDetail;
	packs: PackInfo[] | null;
}) {
	const router = useRouter();
	const ids = useId();
	const c = slot.choice;
	const [pack, setPack] = useState(
		c.kind === "Pack" ? c.detail.uid : c.kind.toLowerCase(),
	);
	const [variant, setVariant] = useState(
		c.kind === "Pack" ? c.detail.variant : "",
	);
	const [pending, setPending] = useState(false);
	const [error, setError] = useState<string | null>(null);

	const { auto, sorted } = packsFor(packs ?? [], slot.game);
	// A saved pack or variant that is no longer installed still shows as itself.
	const options = sorted.map((p) => ({ uid: p.uid, name: p.name }));
	if (c.kind === "Pack" && !options.some((o) => o.uid === c.detail.uid))
		options.push({ uid: c.detail.uid, name: c.detail.uid });
	const chosen = packs?.find((p) => p.uid === pack);
	const variants = (chosen?.variants ?? []).map((v) => ({
		uid: v.uid,
		name: v.display_name || v.uid,
	}));
	if (variant && !variants.some((v) => v.uid === variant))
		variants.push({ uid: variant, name: variant });

	const choice = choiceOf(pack, variant);
	const unchanged = JSON.stringify(choice) === JSON.stringify(c);

	async function save() {
		setPending(true);
		setError(null);
		try {
			await setSlotPack(slot.name, choice);
			await router.invalidate();
		} catch (e) {
			setError(String(e));
		} finally {
			setPending(false);
		}
	}

	return (
		<section aria-labelledby={`${ids}-h`} className="space-y-2">
			<h3 id={`${ids}-h`} className="font-semibold">
				{m.slot_choose_heading()}
			</h3>
			<form
				className="flex flex-wrap items-end gap-3 text-sm"
				aria-busy={pending}
				onSubmit={(e) => {
					e.preventDefault();
					save();
				}}
			>
				<div className="flex min-w-0 flex-col gap-1">
					<label htmlFor={`${ids}-pack`}>{m.slot_choose_pack()}</label>
					<select
						id={`${ids}-pack`}
						className={`${input} max-w-full`}
						value={pack}
						disabled={pending || !packs}
						onChange={(e) => {
							const uid = e.target.value;
							setPack(uid);
							setVariant(
								packs?.find((p) => p.uid === uid)?.variants[0]?.uid ?? "",
							);
						}}
					>
						<option value="auto">
							{auto
								? m.slot_choose_auto({ pack: auto.name })
								: m.slot_choose_auto_none()}
						</option>
						<option value="none">{m.slot_choose_none()}</option>
						{options.map((o) => (
							<option key={o.uid} value={o.uid}>
								{o.name}
							</option>
						))}
					</select>
				</div>
				{choice.kind === "Pack" && (
					<div className="flex min-w-0 flex-col gap-1">
						<label htmlFor={`${ids}-variant`}>{m.slot_choose_variant()}</label>
						<select
							id={`${ids}-variant`}
							className={`${input} max-w-full`}
							value={variant}
							disabled={pending}
							onChange={(e) => setVariant(e.target.value)}
						>
							{variants.map((v) => (
								<option key={v.uid} value={v.uid}>
									{v.name}
								</option>
							))}
						</select>
					</div>
				)}
				<button
					type="submit"
					className={primary}
					disabled={
						pending || unchanged || (choice.kind === "Pack" && !variant)
					}
				>
					{pending ? m.slot_choose_saving() : m.slot_choose_save()}
				</button>
			</form>
			{error && (
				<p role="alert" className="text-sm text-red-700">
					{m.slot_choose_failed({ error })}
				</p>
			)}
		</section>
	);
}

/** The slot's mute and, when it has logic, its goal: the current one, a pick and a way back. */
function Notifications({ slot, none }: { slot: SlotDetail; none: boolean }) {
	const router = useRouter();
	const ids = useId();
	// Your last click wins over the slot's data: a reload started before the save is stale.
	const [clicked, setClicked] = useState<boolean | null>(null);
	const [text, setText] = useState("");
	const [names, setNames] = useState<string[] | null>(null);
	const [saved, setSaved] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const busy = useRef(false);
	const goalInput = useRef<HTMLInputElement>(null);
	const { goal } = slot;

	/** Lists the locations once; an empty list (the slot never connected) is asked for again. */
	function loadNames() {
		if (names?.length) return;
		getHintNames(slot.name).then(
			(n) => setNames(n?.locations ?? []),
			(e) => {
				console.warn("get_hint_names failed", e);
				setNames([]);
			},
		);
	}

	/** Runs one save at a time; true if it worked. */
	async function save(
		run: () => Promise<void>,
		failed: (p: { error: string }) => string,
	) {
		busy.current = true;
		setSaved(false);
		setError(null);
		try {
			await run();
			router.invalidate();
			return true;
		} catch (e) {
			setError(failed({ error: String(e) }));
			return false;
		} finally {
			busy.current = false;
		}
	}

	async function mute(muted: boolean) {
		if (busy.current) return;
		setClicked(muted);
		if (!(await save(() => setSlotMuted(slot.name, muted), m.slot_mute_failed)))
			setClicked(!muted);
	}

	async function pick(location: string | null) {
		if (busy.current) return;
		if (
			!(await save(() => setSlotGoal(slot.name, location), m.slot_goal_failed))
		)
			return;
		setSaved(true);
		setText((t) => (t === location ? "" : t));
		// The button just used is about to be disabled or removed.
		goalInput.current?.focus();
	}

	const listed = names?.includes(text) ?? false;
	const reason =
		!text || !names || listed
			? null
			: names.length
				? m.hints_request_unknown_location()
				: m.slot_goal_no_names();
	const level = goal && levelBadge(goal.level);

	return (
		<section aria-labelledby={`${ids}-h`} className="space-y-2 text-sm">
			<h3 id={`${ids}-h`} className="text-base font-semibold">
				{m.slot_notify_heading()}
			</h3>
			<div>
				<label className="inline-flex items-center gap-2">
					<input
						type="checkbox"
						checked={clicked ?? slot.muted}
						aria-describedby={`${ids}-mute-help`}
						onChange={(e) => mute(e.target.checked)}
					/>
					{m.slot_mute()}
				</label>
				<p id={`${ids}-mute-help`} className="text-neutral-600">
					{m.slot_mute_help()}
				</p>
			</div>
			{!none && (
				<>
					<p className="break-words">
						{!goal
							? m.slot_goal_none()
							: !goal.picked
								? m.slot_goal_automatic({ location: goal.location })
								: // Rust's placeholder until the slot connects (see `SlotDetail`).
									goal.location === "Unknown"
									? m.slot_goal_picked_unnamed()
									: m.slot_goal_picked({ location: goal.location })}
						{level && (
							<span className={`ml-2 ${badge} ${level.tone}`}>
								{level.text}
							</span>
						)}
					</p>
					<form
						className="flex flex-wrap items-end gap-3"
						onSubmit={(e) => {
							e.preventDefault();
							if (listed) pick(text);
						}}
					>
						<div className="flex w-72 max-w-full flex-col gap-1">
							<label htmlFor={`${ids}-goal`}>{m.slot_goal_location()}</label>
							<input
								ref={goalInput}
								id={`${ids}-goal`}
								className={input}
								list={`${ids}-names`}
								autoComplete="off"
								value={text}
								aria-invalid={reason !== null}
								aria-describedby={`${ids}-goal-help ${ids}-note`}
								onFocus={loadNames}
								onChange={(e) => {
									setText(e.target.value);
									setSaved(false);
									if (names?.length === 0) loadNames();
								}}
							/>
							<datalist id={`${ids}-names`}>
								{names?.map((n) => (
									<option key={n} value={n} />
								))}
							</datalist>
						</div>
						<button type="submit" className={primary} disabled={!listed}>
							{m.slot_goal_set()}
						</button>
						{goal?.picked && (
							<button
								type="button"
								className={secondary}
								onClick={() => pick(null)}
							>
								{m.slot_goal_use_automatic()}
							</button>
						)}
					</form>
					<p id={`${ids}-goal-help`} className="text-neutral-600">
						{goal && goal.level === null && slot.logic.kind === "Ready"
							? m.slot_goal_no_level()
							: m.slot_goal_help()}
					</p>
					<p
						id={`${ids}-note`}
						role="status"
						className={reason ? "text-red-700" : ""}
					>
						{reason ?? (saved && m.slot_goal_saved())}
					</p>
				</>
			)}
			{error && (
				<p role="alert" className="text-red-700">
					{error}
				</p>
			)}
		</section>
	);
}

export function SlotPage() {
	const { id } = route.useParams();
	const s = route.useLoaderData();
	const search = route.useSearch();
	const navigate = route.useNavigate();
	const ids = useId();
	const router = useRouter();
	// Read once per visit: listing rescans the packs folders, and the page reloads on every
	// overview event.
	const [packs, setPacks] = useState<PackInfo[] | null>(null);
	useEffect(() => {
		listPacks().then(setPacks, (e) => console.warn("list_packs failed", e));
	}, []);

	// Items, locations and levels change with the room: reload on every overview event.
	useEffect(() => {
		const unlisten = onOverview(() => router.invalidate());
		return () => {
			unlisten.then((f) => f());
		};
	}, [router]);

	const back = (
		<Link to="/room/$id" params={{ id }} className="text-sm underline">
			{m.slot_back()}
		</Link>
	);

	if (!s)
		return (
			<main className="mx-auto max-w-screen-lg space-y-4 p-4">
				{back}
				<p
					role="alert"
					className="rounded border border-amber-300 bg-amber-50 p-3 text-sm"
				>
					{m.slot_not_found()}
				</p>
			</main>
		);

	// A pack that loaded but maps nothing has no logic either.
	const none = !s.pack || s.logic.kind === "NoPack";
	const status =
		s.logic.kind === "Loading" || s.logic.kind === "Failed"
			? logicCell(s.logic).text
			: null;
	// The logic counts every error the pack logged; `s.errors` lists only the first few.
	const errorCount =
		s.logic.kind === "Ready" || s.logic.kind === "NoPack"
			? Math.max(s.logic.detail.errors, s.errors.length)
			: s.errors.length;

	const view = viewOf(search.view, !!s.pack);
	const show = (v: SlotView) =>
		navigate({ search: { view: v }, replace: true });
	const tabs: [SlotView, string][] = [
		["tracker", m.slot_tab_tracker()],
		["details", m.slot_tab_details()],
	];
	// Arrow keys move between the two tabs (ARIA tabs pattern, automatic activation).
	function onTabKey(e: KeyboardEvent) {
		if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
		e.preventDefault();
		const next = view === "tracker" ? "details" : "tracker";
		show(next);
		document.getElementById(`${ids}-tab-${next}`)?.focus();
	}

	return (
		<main
			className={`space-y-6 p-4 ${view === "details" ? "mx-auto max-w-screen-lg" : ""}`}
		>
			<div className="space-y-1">
				{back}
				<h2 className="text-xl font-semibold break-words">{s.name}</h2>
				<p className="text-sm text-neutral-600">{s.game}</p>
				{s.pack ? (
					<p className="text-sm break-words">
						{m.slot_pack({
							name: s.pack.name,
							version: s.pack.version,
							variant:
								packs
									?.find((p) => p.uid === s.pack?.uid)
									?.variants.find((v) => v.uid === s.pack?.variant)
									?.display_name || s.pack.variant,
						})}
						{status && (
							<span
								className={`ml-2 ${s.logic.kind === "Failed" ? "text-red-700" : "text-neutral-500"}`}
							>
								{status}
							</span>
						)}
						{none && (
							<span className={`ml-2 ${noLogic}`}>
								{m.overview_logic_none()}
							</span>
						)}
					</p>
				) : (
					<div className="text-sm">
						<span className={noLogic}>{m.overview_logic_none()}</span>
						<p className="mt-1 text-neutral-600">{m.slot_no_logic_folders()}</p>
						<ul className="list-inside list-disc break-all text-neutral-600">
							{s.pack_dirs.map((d) => (
								<li key={d}>
									<code>{d}</code>
								</li>
							))}
						</ul>
					</div>
				)}
			</div>

			<div
				role="tablist"
				aria-label={m.slot_tabs()}
				className="flex gap-1 border-b border-neutral-200"
			>
				{tabs.map(([v, label]) => (
					<button
						key={v}
						type="button"
						role="tab"
						id={`${ids}-tab-${v}`}
						aria-selected={view === v}
						aria-controls={`${ids}-panel`}
						tabIndex={view === v ? 0 : -1}
						onClick={() => show(v)}
						onKeyDown={onTabKey}
						className={`-mb-px border-b-2 px-3 py-1.5 text-sm ${view === v ? "border-neutral-900 font-semibold" : "border-transparent text-neutral-600 hover:text-neutral-900"}`}
					>
						{label}
					</button>
				))}
			</div>

			<div
				role="tabpanel"
				id={`${ids}-panel`}
				aria-labelledby={`${ids}-tab-${view}`}
				className="space-y-6"
			>
				{view === "tracker" ? (
					!s.pack ? (
						<p className="text-sm text-neutral-500">{m.pack_none()}</p>
					) : s.logic.kind === "Ready" || s.logic.kind === "NoPack" ? (
						// NoPack with a pack: it maps no AP location but still runs, for manual tracking.
						<PackView key={s.name} name={s.name} />
					) : (
						// Loading or Failed: the pack line above says which.
						<p role="status" className="text-sm text-neutral-500">
							{status}
						</p>
					)
				) : (
					<SlotDetails
						slot={s}
						packs={packs}
						errorCount={errorCount}
						none={none}
					/>
				)}
			</div>
		</main>
	);
}

/** The M2 page: the pack chooser, the notifications, the pack's errors, received items and missing locations. */
function SlotDetails({
	slot: s,
	packs,
	errorCount,
	none,
}: {
	slot: SlotDetail;
	packs: PackInfo[] | null;
	errorCount: number;
	none: boolean;
}) {
	return (
		<>
			<PackChooser key={JSON.stringify(s.choice)} slot={s} packs={packs} />

			<Notifications key={s.name} slot={s} none={none} />

			{s.errors.length > 0 && (
				<details className="rounded border border-red-200 bg-red-50 p-3 text-sm">
					<summary className="cursor-pointer font-medium text-red-800">
						{m.slot_errors({ count: errorCount })}
					</summary>
					{errorCount > s.errors.length && (
						<p className="mt-2 text-red-800">
							{m.slot_errors_shown({ count: s.errors.length })}
						</p>
					)}
					<ul className="mt-2 space-y-1 break-words font-mono text-xs">
						{s.errors.map((e, i) => (
							// biome-ignore lint/suspicious/noArrayIndexKey: a static list; messages may repeat.
							<li key={i}>{e}</li>
						))}
					</ul>
				</details>
			)}

			<div className="grid gap-6 min-[800px]:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
				<section aria-labelledby="slot-items">
					<h3 id="slot-items" className="mb-2 font-semibold">
						{m.slot_items_heading()}
					</h3>
					{s.items.length === 0 ? (
						<p className="text-sm text-neutral-500">{m.slot_items_empty()}</p>
					) : (
						<ul className="divide-y divide-neutral-200 text-sm">
							{s.items.map((it) => (
								<li key={it.name} className="flex justify-between gap-2 py-1">
									<span className="break-words">{it.name}</span>
									<span className="tabular-nums text-neutral-600">
										×{it.count}
									</span>
								</li>
							))}
						</ul>
					)}
				</section>

				<section aria-labelledby="slot-missing">
					<h3
						id="slot-missing"
						className="mb-2 flex items-center gap-2 font-semibold"
					>
						{m.slot_missing_heading()}
						{none && <span className={noLogic}>{m.overview_logic_none()}</span>}
					</h3>
					{s.missing.length === 0 ? (
						<p className="text-sm text-neutral-500">{m.slot_missing_empty()}</p>
					) : (
						<ul className="divide-y divide-neutral-200 text-sm">
							{s.missing.map((loc) => {
								const b = s.pack ? levelBadge(loc.level) : null;
								return (
									<li
										key={loc.id}
										className="flex items-center justify-between gap-2 py-1"
									>
										<span className="break-words">{loc.name}</span>
										{b && (
											<span className={`${badge} shrink-0 ${b.tone}`}>
												{b.text}
											</span>
										)}
									</li>
								);
							})}
						</ul>
					)}
				</section>
			</div>
		</>
	);
}
