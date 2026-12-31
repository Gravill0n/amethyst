import {
	getRouteApi,
	Link,
	useNavigate,
	useRouter,
} from "@tanstack/react-router";
import { Lock, Plus, Trash2, TriangleAlert } from "lucide-react";
import { useRef, useState } from "react";
import type { RoomSummary } from "../ipc.ts";
import { focusAfter, useLeft } from "../leave.ts";
import { connect, disconnect, useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { connection } from "../shell/Sidebar.tsx";
import { PageHeader } from "../ui.tsx";
import { DeleteRoom } from "./delete-room.tsx";
import { primary, secondary } from "./room-form.tsx";

const route = getRouteApi("/");

export function RoomList() {
	const { rooms } = route.useLoaderData();
	const overview = useOverview();
	const active = overview?.room_id;
	const state = overview && connection(overview);
	const router = useRouter();
	const navigate = useNavigate();
	const start = useLeft();
	const main = useRef<HTMLElement>(null);
	const [busy, setBusy] = useState(false);
	const [toDelete, setToDelete] = useState<RoomSummary | null>(null);
	const [notice, setNotice] = useState<string | null>(null);

	async function run(action: () => Promise<void>, failed: string) {
		if (busy) return;
		setBusy(true);
		setNotice(null);
		try {
			await action();
		} catch {
			setNotice(failed);
		} finally {
			setBusy(false);
		}
	}

	const onDisconnect = () => run(disconnect, m.rooms_disconnect_failed());
	const onConnect = (id: string) =>
		run(async () => {
			const left = start();
			await connect(id);
			if (!left()) await navigate({ to: "/room/$id", params: { id } });
		}, m.rooms_connect_failed());

	async function onDeleted(warning: string | null) {
		setNotice(warning);
		await router.invalidate();
		// The button that had the focus went with its room.
		focusAfter(main.current);
	}

	const add = (
		<Link to="/rooms/new" className={primary}>
			<Plus aria-hidden size={18} />
			{m.rooms_add()}
		</Link>
	);

	return (
		<main
			ref={main}
			tabIndex={-1}
			className="max-w-5xl space-y-4.5 p-4 leading-5.5 outline-none"
		>
			<PageHeader title={m.rooms_heading()} sub={m.rooms_one_connected()}>
				{rooms.length > 0 && add}
			</PageHeader>

			{notice && (
				<p
					role="alert"
					className="flex items-center gap-2 rounded border border-warn bg-panel p-3"
				>
					<TriangleAlert aria-hidden size={16} className="shrink-0" />
					{notice}
				</p>
			)}

			{rooms.length === 0 ? (
				<section className="rounded-lg border border-dashed border-line p-8 text-center">
					<h2 className="text-lg">{m.rooms_empty_title()}</h2>
					<p className="mt-1 mb-4 text-dim">{m.rooms_empty_body()}</p>
					{add}
				</section>
			) : (
				<ul className="border-t border-line">
					{rooms.map((room) => {
						const connected = room.id === active;
						return (
							<li
								key={room.id}
								aria-label={room.name}
								className="flex flex-wrap items-center gap-3 border-b border-raised py-4.5"
							>
								<div className="min-w-0 flex-1 basis-70 tight:basis-full">
									<h2 className="flex items-center gap-2.5 text-lg leading-6.5 wrap-anywhere">
										{room.name}
										{room.has_password && (
											<Lock
												role="img"
												aria-label={m.rooms_has_password()}
												size={15}
												className="shrink-0 text-dim"
											/>
										)}
									</h2>
									<p className="mt-1 text-dim wrap-anywhere">{room.server}</p>
									<p className="text-dim wrap-anywhere">
										{m.rooms_games({
											count: room.my_slots.length,
											seed: room.seed_name,
										})}
									</p>
								</div>
								{connected && state && (
									<span
										className={`font-semibold ${state.all ? "text-ok" : "text-warn"}`}
									>
										{state.text}
									</span>
								)}
								<div className="flex flex-wrap gap-2">
									{/* One element for both, never `disabled`: it keeps the focus when the room
									    connects, disconnects or fails to. */}
									<button
										type="button"
										aria-label={
											connected
												? undefined
												: m.rooms_connect_room({ name: room.name })
										}
										onClick={() =>
											connected ? onDisconnect() : onConnect(room.id)
										}
										aria-disabled={busy}
										className={`${secondary} aria-disabled:opacity-50`}
									>
										{connected ? m.rooms_disconnect() : m.rooms_connect()}
									</button>
									{connected && (
										<Link
											to="/room/$id"
											params={{ id: room.id }}
											aria-label={m.rooms_open_room({ name: room.name })}
											className={primary}
										>
											{m.rooms_open()}
										</Link>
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
										className="grid size-11 place-items-center rounded-lg text-danger hover:bg-raised"
									>
										<Trash2 aria-hidden size={18} />
									</button>
								</div>
							</li>
						);
					})}
				</ul>
			)}

			<DeleteRoom
				room={toDelete}
				onClose={() => setToDelete(null)}
				onDeleted={onDeleted}
			/>
		</main>
	);
}
