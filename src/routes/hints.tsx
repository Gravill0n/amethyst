import { getRouteApi, Link } from "@tanstack/react-router";
import { useEffect, useState } from "react";
import { type HintRow, type Overview, onOverview } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { Part } from "./chat-panel.tsx";

const route = getRouteApi("/room/$id/hints");

/** Whether one of your slots receives the item (for you) or holds it in its world (against you). */
export function hintMarks(h: HintRow, mine: Set<string>) {
	return { forYou: mine.has(h.receiving), againstYou: mine.has(h.finding) };
}

/** "Found", else "Not found · " and the HintStatus label (0 unspecified, 10 no priority, 20 avoid,
 * 30 priority). */
export function hintStatusLabel(h: HintRow): string {
	if (h.found || h.status === 40) return m.hints_status_found();
	return m.hints_not_found({
		status: STATUS_LABEL[h.status]?.() ?? m.hints_status_unspecified(),
	});
}

const STATUS_LABEL: Record<number, () => string> = {
	10: m.hints_status_no_priority,
	20: m.hints_status_avoid,
	30: m.hints_status_priority,
};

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
	const [live, setLive] = useState<Overview | null>(null);
	// Events are newer than the loader's snapshot; ignore another room's.
	const o = live?.room_id === id ? live : loaded;

	useEffect(() => {
		const unlisten = onOverview(setLive);
		return () => {
			unlisten.then((f) => f());
		};
	}, []);

	const mine = new Set(o.slots.filter((s) => s.mine).map((s) => s.name));
	const th = "p-2 font-medium";

	return (
		<main className="mx-auto max-w-screen-2xl space-y-4 p-4">
			<div className="flex flex-wrap items-center justify-between gap-2">
				<h2 className="text-xl font-semibold">{m.hints_heading()}</h2>
				<Link to="/room/$id" params={{ id }} className="text-sm underline">
					{m.slot_back()}
				</Link>
			</div>

			{o.hints.length === 0 ? (
				<p role="status" className="p-2 text-sm text-neutral-600">
					{m.hints_empty()}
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
							{o.hints.map((h) => {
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
