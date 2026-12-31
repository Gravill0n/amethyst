import { useEffect, useRef, useState } from "react";
import { deleteRoom } from "../ipc.ts";
import { useLeft } from "../leave.ts";
import { loadOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { Alert, button, modal, secondary } from "./room-form.tsx";

/** Asks before deleting `room`; closed while it is null. A failure is shown in the dialog. */
export function DeleteRoom(props: {
	room: { id: string; name: string } | null;
	onClose: () => void;
	/** `warning`: what couldn't be deleted with it. `left`: you went to another page meanwhile. */
	onDeleted: (warning: string | null, left: boolean) => void;
}) {
	const { room } = props;
	const dialog = useRef<HTMLDialogElement>(null);
	const [pending, setPending] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const start = useLeft();

	useEffect(() => {
		if (room) dialog.current?.showModal();
	}, [room]);

	async function onConfirm() {
		if (!room || pending) return;
		const left = start();
		setPending(true);
		setError(null);
		try {
			const res = await deleteRoom(room.id);
			// It may have been the connected one.
			await loadOverview().catch(() => {});
			dialog.current?.close();
			props.onDeleted(
				res.keyring_unavailable ? m.rooms_delete_keyring_warning() : null,
				left(),
			);
		} catch {
			setError(m.rooms_delete_failed());
		} finally {
			setPending(false);
		}
	}

	return (
		<dialog
			ref={dialog}
			aria-labelledby="delete-title"
			onClose={() => {
				setError(null);
				props.onClose();
			}}
			className={modal}
		>
			<h2 id="delete-title" className="text-xl wrap-anywhere">
				{room && m.rooms_delete_title({ name: room.name })}
			</h2>
			<p className="mt-2 mb-4 text-dim">{m.rooms_delete_body()}</p>
			<Alert text={error} />
			<div className="mt-4 flex justify-end gap-2">
				<button
					type="button"
					onClick={() => dialog.current?.close()}
					className={secondary}
				>
					{m.rooms_delete_cancel()}
				</button>
				<button
					type="button"
					// Not the rest of a double click on what opened this, which was in its place.
					onClick={(e) => e.detail < 2 && onConfirm()}
					aria-disabled={pending}
					className={`${button} bg-danger font-bold text-deep hover:bg-danger/90 aria-disabled:opacity-50`}
				>
					{m.rooms_delete_confirm()}
				</button>
			</div>
		</dialog>
	);
}
