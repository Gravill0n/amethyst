import { getRouteApi, Link, useRouter } from "@tanstack/react-router";
import { Lock, Plus, Trash2, TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { deleteRoom, type RoomSummary } from "../ipc.ts";
import { m } from "../paraglide/messages.js";

const route = getRouteApi("/");

const button =
	"inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-sm font-medium";
const primary = `${button} bg-neutral-900 text-white hover:bg-neutral-700`;
const secondary = `${button} border border-neutral-300 hover:bg-neutral-100`;

export function RoomList() {
	const { rooms, active } = route.useLoaderData();
	const router = useRouter();
	const [toDelete, setToDelete] = useState<RoomSummary | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const dialog = useRef<HTMLDialogElement>(null);

	useEffect(() => {
		if (toDelete) dialog.current?.showModal();
		else dialog.current?.close();
	}, [toDelete]);

	async function confirmDelete() {
		if (!toDelete) return;
		setToDelete(null);
		try {
			const res = await deleteRoom(toDelete.id);
			setNotice(
				res.keyring_unavailable ? m.rooms_delete_keyring_warning() : null,
			);
		} catch {
			setNotice(m.rooms_delete_failed());
		}
		await router.invalidate();
	}

	return (
		<main className="mx-auto max-w-3xl p-4">
			<div className="mb-4 flex items-center justify-between">
				<h2 className="text-xl font-semibold">{m.rooms_heading()}</h2>
				{rooms.length > 0 && (
					<Link to="/rooms/new" className={primary}>
						<Plus aria-hidden size={16} />
						{m.rooms_add()}
					</Link>
				)}
			</div>

			{notice && (
				<p
					role="alert"
					className="mb-4 flex items-center gap-2 rounded border border-amber-300 bg-amber-50 p-3 text-sm"
				>
					<TriangleAlert aria-hidden size={16} />
					{notice}
				</p>
			)}

			{rooms.length === 0 ? (
				<section className="rounded border border-dashed border-neutral-300 p-8 text-center">
					<h3 className="font-medium">{m.rooms_empty_title()}</h3>
					<p className="mt-1 mb-4 text-sm text-neutral-600">
						{m.rooms_empty_body()}
					</p>
					<Link to="/rooms/new" className={primary}>
						<Plus aria-hidden size={16} />
						{m.rooms_add()}
					</Link>
				</section>
			) : (
				<ul className="divide-y divide-neutral-200 rounded border border-neutral-200">
					{rooms.map((room) => (
						<li
							key={room.id}
							aria-label={room.name}
							className="flex flex-wrap items-center gap-3 p-3"
						>
							<div className="min-w-0 flex-1">
								<h3 className="flex items-center gap-2 font-medium">
									{room.name}
									{room.has_password && (
										<Lock
											role="img"
											aria-label={m.rooms_has_password()}
											size={14}
										/>
									)}
									{room.id === active && (
										<span className="rounded bg-emerald-100 px-1.5 text-xs text-emerald-800">
											{m.rooms_active()}
										</span>
									)}
								</h3>
								<dl className="mt-1 flex flex-wrap gap-x-4 text-sm text-neutral-600">
									<div className="flex gap-1">
										<dt>{m.rooms_server()}</dt>
										<dd className="font-mono">{room.server}</dd>
									</div>
									<div className="flex gap-1">
										<dt>{m.rooms_seed()}</dt>
										<dd className="font-mono">{room.seed_name}</dd>
									</div>
								</dl>
								<p className="text-sm text-neutral-600">
									{m.rooms_my_slots({ count: room.my_slots.length })}
								</p>
							</div>
							<Link
								to="/room/$id"
								params={{ id: room.id }}
								aria-label={m.rooms_open_room({ name: room.name })}
								className={secondary}
							>
								{m.rooms_open()}
							</Link>
							<Link
								to="/room/$id/edit"
								params={{ id: room.id }}
								aria-label={m.rooms_edit_room({ name: room.name })}
								className={secondary}
							>
								{m.rooms_edit()}
							</Link>
							<button
								type="button"
								aria-label={m.rooms_delete_room({ name: room.name })}
								onClick={() => setToDelete(room)}
								className={`${button} text-red-700 hover:bg-red-50`}
							>
								<Trash2 aria-hidden size={16} />
							</button>
						</li>
					))}
				</ul>
			)}

			<dialog
				ref={dialog}
				aria-labelledby="delete-title"
				onClose={() => setToDelete(null)}
				className="m-auto max-w-sm rounded p-4 backdrop:bg-black/40"
			>
				<h3 id="delete-title" className="font-semibold">
					{toDelete && m.rooms_delete_title({ name: toDelete.name })}
				</h3>
				<p className="mt-2 text-sm text-neutral-600">{m.rooms_delete_body()}</p>
				<div className="mt-4 flex justify-end gap-2">
					<button
						type="button"
						onClick={() => setToDelete(null)}
						className={secondary}
					>
						{m.rooms_delete_cancel()}
					</button>
					<button
						type="button"
						onClick={confirmDelete}
						className={`${button} bg-red-700 text-white hover:bg-red-600`}
					>
						{m.rooms_delete_confirm()}
					</button>
				</div>
			</dialog>
		</main>
	);
}
