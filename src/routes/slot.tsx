import { getRouteApi, Link, useRouter } from "@tanstack/react-router";
import { useEffect } from "react";
import {
	type AccessibilityLevel,
	getSlot,
	onOverview,
	type SlotDetail,
} from "../ipc.ts";
import { logicCell } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { loadOverview } from "./room.tsx";

const route = getRouteApi("/room/$id/slot/$slot");

/** Opens room `id` (activating it if needed), then reads its slot; null if not one of yours. */
export async function loadSlot(
	id: string,
	slot: string,
): Promise<SlotDetail | null> {
	await loadOverview(id);
	return getSlot(slot);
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

const badge = "rounded px-1.5 py-0.5 text-xs";
const noLogic = `${badge} bg-slate-100 text-slate-800`;

export function SlotPage() {
	const { id } = route.useParams();
	const s = route.useLoaderData();
	const router = useRouter();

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

	const status =
		s.logic.kind === "Loading" || s.logic.kind === "Failed"
			? logicCell(s.logic).text
			: null;

	return (
		<main className="mx-auto max-w-screen-lg space-y-6 p-4">
			<div className="space-y-1">
				{back}
				<h2 className="text-xl font-semibold break-words">{s.name}</h2>
				<p className="text-sm text-neutral-600">{s.game}</p>
				{s.pack ? (
					<p className="text-sm break-words">
						{m.slot_pack({
							name: s.pack.name,
							version: s.pack.version,
							variant: s.pack.variant,
						})}
						{status && (
							<span
								className={`ml-2 ${s.logic.kind === "Failed" ? "text-red-700" : "text-neutral-500"}`}
							>
								{status}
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

			{s.errors.length > 0 && (
				<details className="rounded border border-red-200 bg-red-50 p-3 text-sm">
					<summary className="cursor-pointer font-medium text-red-800">
						{m.slot_errors({ count: s.errors.length })}
					</summary>
					<ul className="mt-2 space-y-1 break-words font-mono text-xs">
						{s.errors.map((e) => (
							<li key={e}>{e}</li>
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
						{!s.pack && (
							<span className={noLogic}>{m.overview_logic_none()}</span>
						)}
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
		</main>
	);
}
