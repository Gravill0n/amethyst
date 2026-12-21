import { useNavigate } from "@tanstack/react-router";
import { type FormEvent, useState } from "react";
import { probeRoom, type RoomProbe, saveRoom } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import {
	Alert,
	errorText,
	input,
	PasswordField,
	primary,
	RoomUrlField,
	ServerField,
	SlotChecklist,
	SlotField,
	secondary,
	serverError,
	useRoomPage,
} from "./room-form.tsx";

export function RoomSetup() {
	const navigate = useNavigate();
	const [server, setServer] = useState("");
	const [password, setPassword] = useState("");
	const [slot, setSlot] = useState("");
	const [errors, setErrors] = useState<{
		server: string | null;
		slot: string | null;
	}>({ server: null, slot: null });
	const [error, setError] = useState<string | null>(null);
	const [pending, setPending] = useState(false);
	const [probe, setProbe] = useState<RoomProbe | null>(null);
	const [mine, setMine] = useState<Set<string>>(new Set());
	const [name, setName] = useState("");
	const room = useRoomPage(server, setServer);

	async function onProbe(e: FormEvent) {
		e.preventDefault();
		// Enter in the URL field skips its blur: resolve what it holds now (no-op if already done).
		const target = (await room.resolve(room.roomUrl)) ?? server;
		const next = {
			server: serverError(target),
			slot: slot.trim() ? null : m.setup_required(),
		};
		setErrors(next);
		setError(null);
		if (next.server || next.slot) return;
		setPending(true);
		try {
			const res = await probeRoom({
				server: target.trim(),
				password,
				slot: slot.trim(),
			});
			if (res.ok) {
				setProbe(res.value);
				setMine(new Set([slot.trim()]));
			} else setError(errorText(res.error));
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setPending(false);
		}
	}

	async function onSave(e: FormEvent) {
		e.preventDefault();
		if (!probe || mine.size === 0) return;
		setError(null);
		setPending(true);
		try {
			const res = await saveRoom({
				name: name.trim() || probe.seed_name,
				server: server.trim(),
				password: password || undefined,
				known_slot: slot.trim(),
				seed_name: probe.seed_name,
				my_slots: probe.slots
					.filter((s) => mine.has(s.name))
					.map((s) => s.name),
				slots: probe.slots,
				web_tracker: room.page?.web_tracker ?? null,
				team: probe.team,
			});
			if (res.ok)
				await navigate({ to: "/room/$id", params: { id: res.value } });
			else setError(errorText(res.error));
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setPending(false);
		}
	}

	return (
		<main className="mx-auto max-w-3xl p-4">
			<h2 className="mb-4 text-xl font-semibold">{m.setup_heading()}</h2>
			{!probe ? (
				<form noValidate onSubmit={onProbe} className="space-y-4">
					<RoomUrlField room={room} />
					<ServerField
						value={server}
						onChange={setServer}
						error={errors.server}
						autoFilled={room.autoFilled}
					/>
					<PasswordField value={password} onChange={setPassword} />
					<SlotField value={slot} onChange={setSlot} error={errors.slot} />
					<Alert text={error} />
					<button
						type="submit"
						disabled={pending}
						aria-busy={pending}
						className={primary}
					>
						{pending ? m.setup_probing() : m.setup_probe()}
					</button>
				</form>
			) : (
				<form onSubmit={onSave} className="space-y-4">
					<SlotChecklist
						slots={probe.slots}
						seed={probe.seed_name}
						webTracker={!!room.page}
						mine={mine}
						onChange={setMine}
					/>
					<div>
						<label htmlFor="name" className="block text-sm font-medium">
							{m.setup_name()}
						</label>
						<input
							id="name"
							value={name}
							onChange={(e) => setName(e.target.value)}
							placeholder={probe.seed_name}
							className={input}
						/>
					</div>
					<Alert text={error} />
					<div className="flex gap-2">
						<button
							type="button"
							onClick={() => {
								setProbe(null);
								setError(null);
							}}
							className={secondary}
						>
							{m.setup_back()}
						</button>
						<button
							type="submit"
							disabled={pending || mine.size === 0}
							aria-busy={pending}
							className={primary}
						>
							{pending ? m.setup_saving() : m.setup_save()}
						</button>
					</div>
				</form>
			)}
		</main>
	);
}
