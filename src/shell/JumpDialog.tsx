import { type ToOptions, useRouter } from "@tanstack/react-router";
import {
	FileText,
	Gamepad2,
	Lightbulb,
	List,
	LockOpen,
	type LucideIcon,
	Search,
	User,
	Zap,
} from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import {
	getHintNames,
	getSlot,
	type HintNames,
	type Overview,
} from "../ipc.ts";
import { indexGame, indexRoom, type JumpResult, search } from "../jump.ts";
import { currentOverview, useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { relativeTime } from "../routes/room.tsx";
import { Kbd } from "../ui.tsx";
import { openShortcuts } from "./ShortcutsDialog.tsx";

/** The names of your games' items and checks, for as long as their room runs. */
const names = { run: "", bySlot: new Map<string, HintNames>() };

async function readNames(run: string, slot: string) {
	if (names.run !== run) {
		names.run = run;
		names.bySlot.clear();
	}
	const known = names.bySlot.get(slot);
	if (known) return known;
	const read = await getHintNames(slot);
	// None yet before the slot's first connection.
	if (read?.items.length && names.run === run) names.bySlot.set(slot, read);
	return read;
}

const runOf = (o: Overview | null) => (o ? `${o.room_id}\n${o.runner}` : "");

/** The checks and items of your games, read one game after the other so that typing stays fluid. A
 * game that can't be read is left out. */
function useGames(run: string) {
	const [games, setGames] = useState<ReturnType<typeof indexGame>[]>([]);
	const [loading, setLoading] = useState(true);
	useEffect(() => {
		let active = true;
		async function read() {
			for (const { name, mine } of currentOverview()?.slots ?? []) {
				if (!mine) continue;
				const [slot, names] = await Promise.all([
					getSlot(name).catch(() => null),
					readNames(run, name).catch(() => null),
				]);
				if (!active) return;
				if (slot) setGames((g) => [...g, indexGame(slot, names)]);
			}
			setLoading(false);
		}
		setGames([]);
		setLoading(true);
		read();
		return () => {
			active = false;
		};
	}, [run]);
	return { games, loading };
}

const HEADING: Record<JumpResult["kind"], () => string> = {
	game: m.sidebar_games,
	player: m.overview_group_others,
	page: m.jump_pages,
	item: m.jump_items,
	check: m.slot_checks_heading,
	action: m.jump_actions,
};

const ICON: Record<JumpResult["kind"], LucideIcon> = {
	game: Gamepad2,
	player: User,
	page: FileText,
	item: LockOpen,
	check: List,
	action: Zap,
};

/** Which result it is, whatever its place in the list. */
const keyOf = (r: JumpResult) =>
	[r.kind, r.name, "slot" in r && r.slot, "id" in r && r.id].join("\n");

/** What tells a result from others of the same name: its game and its state. */
function detail(r: JumpResult, now: number): string {
	switch (r.kind) {
		case "game":
		case "player":
			return r.game;
		case "item":
			return !r.count
				? m.jump_item_not_received({ slot: r.slot })
				: r.time === null
					? m.jump_item_received({ slot: r.slot })
					: m.jump_item_received_when({
							slot: r.slot,
							when: relativeTime(r.time, now),
						});
		case "check": {
			const state =
				r.state === "in_logic"
					? m.slot_legend_in_logic()
					: r.state === "out_of_logic"
						? m.slot_legend_out_of_logic()
						: r.state === "done"
							? m.slot_legend_done({ count: 1 })
							: m.slot_legend_left({ count: 1 });
			return `${r.slot}, ${state}`;
		}
		default:
			return "";
	}
}

const PAGE = {
	overview: "/room/$id",
	hints: "/room/$id/hints",
	rooms: "/",
	settings: "/settings",
} as const;

/** The page that a result opens in room `id`; what is preset there is in its address. */
function address(r: JumpResult, id: string): ToOptions {
	const slot = (slot: string) =>
		({ to: "/room/$id/slot/$slot", params: { id, slot } }) as const;
	switch (r.kind) {
		case "game":
			return slot(r.name);
		case "player":
			return { to: PAGE.overview, params: { id }, search: { player: r.name } };
		case "page":
			return { to: PAGE[r.page], params: { id } };
		case "item":
			return {
				...slot(r.slot),
				search: r.count ? { items: "all" } : { hint: r.name },
			};
		case "check": {
			const view =
				r.state === "in_logic" || r.state === "done" ? r.state : "left";
			return { ...slot(r.slot), search: { view, filter: r.name } };
		}
		case "action":
			return { to: "/rooms/new" };
	}
}

function Jump(props: { close: () => void; onLeave: () => void }) {
	const router = useRouter();
	const o = useOverview();
	const { games, loading } = useGames(runOf(o));
	const id = useId();
	const [now] = useState(Date.now);
	const [query, setQuery] = useState("");
	/** The result that Enter opens, by `keyOf`: others can come before it while the games load. */
	const [active, setActive] = useState<string>();
	const index = useMemo(() => [...indexRoom(o), ...games.flat()], [o, games]);
	const groups = useMemo(() => search(index, query), [index, query]);
	const results = groups.flatMap((g) => g.results);
	const at = Math.max(
		0,
		results.findIndex((r) => keyOf(r) === active),
	);
	const current = results[at];
	if (current && keyOf(current) !== active) setActive(keyOf(current));

	const optionId = (r: JumpResult) => `${id}-${encodeURIComponent(keyOf(r))}`;
	const currentId = current && optionId(current);
	// biome-ignore lint/correctness/useExhaustiveDependencies: also when others came before it.
	useEffect(() => {
		if (currentId)
			document.getElementById(currentId)?.scrollIntoView({ block: "nearest" });
	}, [currentId, at]);

	function choose(r: JumpResult) {
		props.close();
		if (r.kind === "action" && r.action === "shortcuts") return openShortcuts();
		// Not back to what had it, which can be a field of the page already open.
		props.onLeave();
		const { href } = router.buildLocation(address(r, o?.room_id ?? ""));
		// The same address again adds nothing to go back to, but its page must still show the result.
		const same = router.history.location.href === href;
		router.history[same ? "replace" : "push"](href);
	}

	function onKeyDown(e: React.KeyboardEvent) {
		// These keys are the input method's while it composes. WebKit sends the Enter that ends a
		// composition after it, as key 229.
		if (e.nativeEvent.isComposing || e.keyCode === 229) return;
		const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
		if (step) {
			e.preventDefault();
			const next = results.at((at + step) % results.length);
			if (next) setActive(keyOf(next));
		} else if (e.key === "Enter") {
			// Else it would also click the button that gets the focus back.
			e.preventDefault();
			// Held down, it is still the Enter that opened this.
			if (current && !e.repeat) choose(current);
		}
	}

	return (
		<>
			<div className="flex h-15 shrink-0 items-center gap-3 border-b border-line px-4.5">
				<Search aria-hidden size={20} className="shrink-0 text-dim" />
				<input
					type="text"
					role="combobox"
					autoComplete="off"
					spellCheck={false}
					aria-label={m.jump_search()}
					aria-autocomplete="list"
					aria-expanded={results.length > 0}
					aria-controls={`${id}-list`}
					aria-activedescendant={currentId}
					placeholder={m.jump_search()}
					value={query}
					onChange={(e) => {
						setQuery(e.target.value);
						setActive(undefined);
					}}
					onKeyDown={onKeyDown}
					className="min-w-0 flex-1 bg-transparent text-lg outline-none"
				/>
				<button
					type="button"
					aria-label={`${m.shortcuts_close()} (${m.shortcuts_leave_keys()})`}
					onClick={props.close}
					className="-m-2 flex rounded-lg p-2 hover:bg-raised"
				>
					<Kbd id="leave" inList />
				</button>
			</div>
			<div className="relative min-h-0 overflow-y-auto pb-1.5">
				<div
					id={`${id}-list`}
					role="listbox"
					aria-label={m.jump_label()}
					// The field keeps the focus, and with it the keys.
					onMouseDown={(e) => e.preventDefault()}
				>
					{groups.map(({ kind, results }) => (
						// biome-ignore lint/a11y/useSemanticElements: a listbox can't hold a fieldset.
						<div key={kind} role="group" aria-labelledby={`${id}-${kind}`}>
							<div
								id={`${id}-${kind}`}
								className="px-4.5 pt-3 pb-1 text-sm text-dim"
							>
								{HEADING[kind]()}
							</div>
							{results.map((r) => {
								const Icon =
									r.kind === "item" && !r.count ? Lightbulb : ICON[kind];
								return (
									// biome-ignore lint/a11y/useKeyWithClickEvents: the field has the focus, and the keys.
									<div
										key={keyOf(r)}
										id={optionId(r)}
										role="option"
										tabIndex={-1}
										aria-selected={r === current}
										onClick={() => choose(r)}
										className="flex min-h-11.5 scroll-mt-9.5 cursor-pointer items-center gap-3 px-4.5 py-1 hover:bg-raised/50 aria-selected:bg-raised"
									>
										<Icon
											aria-hidden
											size={18}
											className="shrink-0 text-accent"
										/>
										<span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-3 wrap-anywhere">
											<span>{r.name}</span>{" "}
											<span className="text-sm text-dim">{detail(r, now)}</span>
										</span>
										{r === current && (
											<kbd
												aria-hidden
												className="rounded-sm border border-line px-1.5 font-sans text-xs leading-4.5 text-dim"
											>
												{m.jump_enter()}
											</kbd>
										)}
									</div>
								);
							})}
						</div>
					))}
				</div>
				<p
					role="status"
					className="px-4.5 pt-3 pb-1.5 text-dim empty:absolute empty:p-0"
				>
					{query.trim() && loading
						? m.jump_loading()
						: results.length === 0 && m.jump_empty()}
				</p>
			</div>
			<div className="flex shrink-0 flex-wrap items-center gap-x-5 gap-y-2 border-t border-line px-4.5 py-3 text-sm text-dim">
				{games.length > 0 && (
					<span>
						<Kbd id="game1" inList /> {m.jump_games_keys()}
					</span>
				)}
				<span>
					<Kbd id="back" /> <Kbd id="forward" /> {m.jump_history_keys()}
				</span>
				<button
					type="button"
					onClick={() => {
						props.close();
						openShortcuts();
					}}
					className="rounded text-accent"
				>
					<Kbd id="list" />{" "}
					<span className="underline">{m.jump_all_shortcuts()}</span>
				</button>
			</div>
		</>
	);
}

/** "Go to anything": finds a game, a player, a page, an item, a check or an action, and opens it. */
export function JumpDialog(props: {
	/** Another number opens it, empty; 0 while closed. */
	opening: number;
	onClose: () => void;
	/** Gives the focus to the page's column. */
	onLeave: () => void;
}) {
	const { opening } = props;
	const dialog = useRef<HTMLDialogElement>(null);
	// Its content is there by now: the dialog gives the focus to its first field.
	useEffect(() => {
		if (opening) dialog.current?.showModal();
	}, [opening]);
	return (
		<dialog
			ref={dialog}
			aria-label={m.jump_label()}
			// The event comes late: it can be open again by then.
			onClose={(e) => !e.currentTarget.open && props.onClose()}
			className="mx-auto mt-23 mb-4 max-h-[calc(100%-7rem)] w-155 flex-col overflow-hidden rounded-xl border border-line bg-panel leading-5.5 text-ink backdrop:bg-deep/75 open:flex"
		>
			{opening > 0 && (
				<Jump
					key={opening}
					close={() => dialog.current?.close()}
					onLeave={props.onLeave}
				/>
			)}
		</dialog>
	);
}
