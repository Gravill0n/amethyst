import { Link } from "@tanstack/react-router";
import { LockOpen } from "lucide-react";
import type { Overview, SlotDetail } from "../ipc.ts";
import { isLocked, keptBy, unlockItem } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import {
	cell,
	head,
	Locked,
	relativeTime,
	senderText,
	small,
	Table,
	Unlock,
	useNow,
} from "./room.tsx";

/** What your SlotLock slot has instead of checks: the games it locks, those still locked first. */
export function SlotLocks(props: {
	slot: SlotDetail;
	/** The game never connected. */
	unknown: boolean;
	overview: Overview;
}) {
	const { slot, unknown, overview: o } = props;
	const now = useNow();
	const games = keptBy(o, slot.name);
	const open = games.filter((s) => !isLocked(s));
	return (
		<>
			{/* Always there, so that it is announced. */}
			<p role="status" className="text-dim">
				{unknown
					? m.sidebar_not_connected()
					: games.length === 0
						? m.lock_none()
						: m.lock_count({ open: open.length, total: games.length })}
			</p>
			{games.length > 0 && (
				<Table
					caption={m.lock_games()}
					headers={
						<>
							<th scope="col" className={`${head} w-[29%]`}>
								{m.lock_games()}
							</th>
							<th scope="col" className={`${head} w-[22%]`}>
								{m.lock_col_state()}
							</th>
							<th scope="col" className={head}>
								{m.lock_col_unlock()}
							</th>
						</>
					}
				>
					{[...games.filter(isLocked), ...open].map((s) => {
						const item = slot.items.find(
							(it) => it.name === unlockItem(s.name),
						);
						return (
							<tr key={s.name}>
								<th scope="row" className={`${cell} text-left font-normal`}>
									{s.mine ? (
										<Link
											to="/room/$id/slot/$slot"
											params={{ id: o.room_id, slot: s.name }}
											className="font-semibold text-accent underline"
										>
											{s.name}
										</Link>
									) : (
										<span className="font-semibold text-other">{s.name}</span>
									)}
									<span className={`${small} text-dim`}>{s.game}</span>
								</th>
								<td className={cell}>
									{isLocked(s) ? (
										<Locked />
									) : (
										<span className="flex flex-wrap items-center gap-x-1.5 text-sm text-ok">
											<LockOpen aria-hidden size={15} className="shrink-0" />
											{m.lock_open()}
										</span>
									)}
								</td>
								<td className={cell}>
									{isLocked(s) ? (
										<Unlock o={o} s={s} />
									) : (
										item && (
											<span className="text-dim">
												{senderText(item, slot.name)}
												{item.time !== null &&
													` · ${relativeTime(item.time, now)}`}
											</span>
										)
									)}
								</td>
							</tr>
						);
					})}
				</Table>
			)}
			{games.length > 0 && <p className="text-dim">{m.lock_client()}</p>}
		</>
	);
}
