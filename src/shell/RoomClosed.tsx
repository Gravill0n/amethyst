import { useEffect, useRef } from "react";
import type { Overview } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { useConnect } from "../routes/room.tsx";
import { Alert, modal, primary, secondary } from "../routes/room-form.tsx";

/** Says that the connected room closed, once each time, and lets you open it again: Amethyst never
 * does that by itself, as it would keep the room open. */
export function RoomClosed({ overview: o }: { overview: Overview }) {
	const dialog = useRef<HTMLDialogElement>(null);
	const { pending, error, run } = useConnect(o.room_id, true);
	// biome-ignore lint/correctness/useExhaustiveDependencies: a room that is opened again has another runner.
	useEffect(() => {
		if (!o.closed) dialog.current?.close();
		else if (!dialog.current?.open) dialog.current?.showModal();
	}, [o.closed, o.runner]);
	return (
		<dialog ref={dialog} aria-labelledby="closed-title" className={modal}>
			<h2 id="closed-title" className="text-xl">
				{m.closed_heading()}
			</h2>
			<p className="mt-3 wrap-anywhere">
				{m.closed_body({ name: o.room_name })}
			</p>
			<p className="mt-2 text-dim">{m.closed_kept()}</p>
			<p role="status" className="mt-2 text-dim empty:mt-0">
				{pending && m.closed_opening()}
			</p>
			<div className="mt-3 empty:hidden">
				<Alert text={error} />
			</div>
			<div className="mt-4 flex flex-wrap justify-end gap-2">
				<button
					type="button"
					onClick={() => dialog.current?.close()}
					className={secondary}
				>
					{m.closed_stay()}
				</button>
				<button
					type="button"
					onClick={run}
					aria-disabled={pending}
					aria-busy={pending}
					className={`${primary} aria-disabled:opacity-50`}
				>
					{m.closed_reopen()}
				</button>
			</div>
		</dialog>
	);
}
