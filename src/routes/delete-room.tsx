import { useEffect, useRef, useState } from "react";
import { deleteRoom } from "../ipc.ts";
import { loadOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { Alert, button, secondary } from "./room-form.tsx";

/** Asks before deleting `room`; closed while it is null. A failure is shown in the dialog. */
export function DeleteRoom(props: {
	room: { id: string; name: string } | null;
	onClose: () => void;
	/** `warning`: what couldn't be deleted with it. */
	onDeleted: (warning: string | null) => void;
}) {
	const { room } = props;
	const dialog = useRef<HTMLDialogElement>(null);
	const [pending, setPending] = useState(false);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		if (room) dialog.current?.showModal();
	}, [room]);

	async function onConfirm() {
		if (!room || pending) return;
		setPending(true);
		setError(null);
		try {
			const res = await deleteRoom(room.id);
			// It may have been the connected one.
			await loadOverview().catch(() => {});
			dialog.current?.close();
			props.onDeleted(
				res.keyring_unavailable ? m.rooms_delete_keyring_warning() : null,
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
			className="m-auto w-110 rounded-xl border border-line bg-panel px-6 pt-5 pb-6 leading-5.5 text-ink backdrop:bg-deep/75"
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
					onClick={onConfirm}
					aria-disabled={pending}
					className={`${button} bg-danger font-bold text-deep hover:bg-danger/90 aria-disabled:opacity-50`}
				>
					{m.rooms_delete_confirm()}
				</button>
			</div>
		</dialog>
	);
}
