import { Link } from "@tanstack/react-router";
import { Lightbulb, List, Settings } from "lucide-react";
import { useId } from "react";
import type { Overview, SlotRow } from "../ipc.ts";
import { useOverview } from "../live.ts";
import { logicCell } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { ProgressBar } from "../ui.tsx";

// The outline is drawn inside: the scrolling list would cut it.
const entry =
	"group flex shrink-0 rounded-lg px-3 -outline-offset-2 hover:bg-raised aria-[current=page]:bg-raised";
const row = `${entry} min-h-11 items-center gap-2.5`;
const icon = { "aria-hidden": true, size: 18, className: "text-accent" };
/** A link is also current on the pages under its own, unless `exact`. */
const exact = { exact: true, includeSearch: false };

export function Sidebar({ hidden }: { hidden: boolean }) {
	const o = useOverview();
	return (
		<nav
			aria-label={m.sidebar_label()}
			hidden={hidden}
			className="flex w-62 shrink-0 flex-col gap-1 bg-deep px-3 py-4 leading-5.5"
		>
			<Link
				to="/"
				activeOptions={exact}
				className={`${entry} mb-2 min-h-12 items-center gap-2.5`}
			>
				<Crystal />
				<span className="min-w-0">
					<span className="block font-heading text-[17px] font-semibold wrap-anywhere">
						{o ? o.room_name : m.rooms_heading()}
					</span>
					{o && (
						<span className="block text-[13px] leading-4.25 text-dim">
							{connectionText(o)}
						</span>
					)}
				</span>
			</Link>
			{o && <Room o={o} />}
			<Link to="/settings" className={`${row} mt-auto`}>
				<Settings {...icon} />
				{m.settings_heading()}
			</Link>
		</nav>
	);
}

function Room({ o }: { o: Overview }) {
	const heading = useId();
	const params = { id: o.room_id };
	const mine = o.slots.filter((s) => s.mine);
	return (
		<>
			<Link
				to="/room/$id"
				params={params}
				activeOptions={exact}
				className={row}
			>
				<List {...icon} />
				{m.sidebar_overview()}
			</Link>
			<Link to="/room/$id/hints" params={params} className={row}>
				<Lightbulb {...icon} />
				<span className="flex-1">{m.hints_heading()}</span>
				<span className="text-dim">
					{o.hints.filter((h) => !h.found).length}
					<span className="sr-only"> {m.sidebar_hints_left()}</span>
				</span>
			</Link>
			{mine.length > 0 && (
				<>
					<div className="flex justify-between px-3 pt-3.5 pb-1.5 text-sm text-dim">
						<h2 id={heading} className="font-sans font-normal">
							{m.sidebar_games()}
						</h2>
						<span aria-hidden>{m.overview_col_logic()}</span>
					</div>
					<ul
						aria-labelledby={heading}
						className="relative mb-2 flex min-h-0 flex-col gap-1 overflow-y-auto"
					>
						{mine.map((s) => (
							<li key={s.name}>
								<Game room={o.room_id} s={s} />
							</li>
						))}
					</ul>
				</>
			)}
		</>
	);
}

function Game({ room, s }: { room: string; s: SlotRow }) {
	const ready = s.logic?.kind === "Ready";
	const tone = s.stuck ? "text-warn" : ready ? "text-ok" : "text-dim";
	return (
		<Link
			to="/room/$id/slot/$slot"
			params={{ id: room, slot: s.name }}
			className={`${entry} min-h-13 flex-col justify-center gap-1.75`}
		>
			<span className="flex items-center gap-2">
				<span className="min-w-0 flex-1 truncate">{s.name}</span>
				<span className={`${ready ? "font-bold" : ""} tabular-nums ${tone}`}>
					{s.stuck ? m.overview_logic_stuck() : logicCell(s.logic).text}
				</span>
			</span>
			<ProgressBar
				done={s.checked}
				inLogic={s.logic?.kind === "Ready" ? s.logic.detail.in_logic : null}
				total={s.total}
			/>
		</Link>
	);
}

/** About your games only: the other players' connections don't stop you from playing. */
function connectionText(o: Overview): string {
	const mine = o.slots.filter((s) => s.mine);
	const connected = mine.filter((s) => s.state.kind === "Connected").length;
	if (mine.length === 0) return m.sidebar_not_connected();
	return connected === mine.length
		? m.sidebar_connected()
		: m.sidebar_partly_connected({ connected, total: mine.length });
}

function Crystal() {
	return (
		<svg
			aria-hidden="true"
			width="24"
			height="28"
			viewBox="0 0 24 28"
			className="shrink-0"
		>
			<path d="M12 0L2 8v12l10 8z" className="fill-done" />
			<path d="M12 0l10 8v12l-10 8z" className="fill-accent" />
			<path d="M12 0l4 11-4 17-4-17z" className="fill-ink" />
		</svg>
	);
}
