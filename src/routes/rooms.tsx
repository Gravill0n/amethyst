import {
	getRouteApi,
	Link,
	useNavigate,
	useRouter,
} from "@tanstack/react-router";
import { Lock, Plus, Trash2, TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { deleteRoom, type RoomSummary } from "../ipc.ts";
import { connect, loadOverview, useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";

const route = getRouteApi("/");

const button =
	"inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-sm font-medium";
const primary = `${button} bg-accent text-deep hover:bg-accent/90`;
const secondary = `${button} border border-line hover:bg-raised`;

export function RoomList() {
	const { rooms } = route.useLoaderData();
	const active = useOverview()?.room_id;
	const router = useRouter();
	const navigate = useNavigate();
	const [connecting, setConnecting] = useState(false);
	const [toDelete, setToDelete] = useState<RoomSummary | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const dialog = useRef<HTMLDialogElement>(null);

	useEffect(() => {
		if (toDelete) dialog.current?.showModal();
		else dialog.current?.close();
	}, [toDelete]);

	async function onConnect(id: string) {
		setConnecting(true);
		setNotice(null);
		try {
			await connect(id);
			await navigate({ to: "/room/$id", params: { id } });
		} catch {
			setNotice(m.rooms_connect_failed());
		} finally {
			setConnecting(false);
		}
	}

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
		// It may have been the connected one.
		await loadOverview().catch(() => {});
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
					className="mb-4 flex items-center gap-2 rounded border border-warn bg-panel p-3 text-sm"
				>
					<TriangleAlert aria-hidden size={16} />
					{notice}
				</p>
			)}

			{rooms.length === 0 ? (
				<section className="rounded border border-dashed border-line p-8 text-center">
					<h3 className="font-medium">{m.rooms_empty_title()}</h3>
					<p className="mt-1 mb-4 text-sm text-dim">{m.rooms_empty_body()}</p>
					<Link to="/rooms/new" className={primary}>
						<Plus aria-hidden size={16} />
						{m.rooms_add()}
					</Link>
				</section>
			) : (
				<ul className="divide-y divide-raised rounded border border-line">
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
										<span className="rounded bg-raised px-1.5 text-xs text-ok">
											{m.rooms_active()}
										</span>
									)}
								</h3>
								<dl className="mt-1 flex flex-wrap gap-x-4 text-sm text-dim">
									<div className="flex gap-1">
										<dt>{m.rooms_server()}</dt>
										<dd className="font-mono">{room.server}</dd>
									</div>
									<div className="flex gap-1">
										<dt>{m.rooms_seed()}</dt>
										<dd className="font-mono">{room.seed_name}</dd>
									</div>
								</dl>
								<p className="text-sm text-dim">
									{m.rooms_my_slots({ count: room.my_slots.length })}
								</p>
							</div>
							{room.id === active ? (
								<Link
									to="/room/$id"
									params={{ id: room.id }}
									aria-label={m.rooms_open_room({ name: room.name })}
									className={secondary}
								>
									{m.rooms_open()}
								</Link>
							) : (
								<button
									type="button"
									aria-label={m.rooms_connect_room({ name: room.name })}
									onClick={() => onConnect(room.id)}
									disabled={connecting}
									className={secondary}
								>
									{m.rooms_connect()}
								</button>
							)}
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
								className={`${button} text-danger hover:bg-raised`}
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
				className="m-auto max-w-sm rounded border border-line bg-panel p-4 text-ink backdrop:bg-deep/75"
			>
				<h3 id="delete-title" className="font-semibold">
					{toDelete && m.rooms_delete_title({ name: toDelete.name })}
				</h3>
				<p className="mt-2 text-sm text-dim">{m.rooms_delete_body()}</p>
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
						className={`${button} bg-danger text-deep hover:bg-danger/90`}
					>
						{m.rooms_delete_confirm()}
					</button>
				</div>
			</dialog>
		</main>
	);
}
