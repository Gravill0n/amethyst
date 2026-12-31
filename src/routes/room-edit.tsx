import { getRouteApi, useNavigate } from "@tanstack/react-router";
import { TriangleAlert } from "lucide-react";
import { type FormEvent, useState } from "react";
import {
	type PasswordChange,
	probeRoom,
	type RoomEdit,
	resolveRoomPage,
	updateRoom,
} from "../ipc.ts";
import { loadOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import {
	Alert,
	errorText,
	FieldError,
	input,
	PAGE_ERROR,
	PasswordField,
	primary,
	RoomUrlField,
	ServerField,
	SlotChecklist,
	secondary,
	serverError,
	useRoomPage,
} from "./room-form.tsx";

const route = getRouteApi("/room/$id/edit");

export function RoomEditScreen() {
	const room = route.useLoaderData();
	return <EditForm key={room.id} room={room} />;
}

function EditForm({ room }: { room: RoomEdit }) {
	const { from } = route.useSearch();
	const navigate = useNavigate();
	const [name, setName] = useState(room.name);
	const [server, setServer] = useState(room.server);
	const [password, setPassword] = useState("");
	const [clearPassword, setClearPassword] = useState(false);
	const [slots, setSlots] = useState(room.slots);
	const [team, setTeam] = useState(room.team);
	const [mine, setMine] = useState(() => new Set(room.my_slots));
	/** The last check that reached the room: its server, password, seed and whether it matched. */
	const [checked, setChecked] = useState<{
		server: string;
		password: string;
		seed: string;
		ok: boolean;
	} | null>(null);
	const [serverErr, setServerErr] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const [pending, setPending] = useState(false);
	const [saved, setSaved] = useState(false);
	const [refreshing, setRefreshing] = useState(false);
	const [refreshErr, setRefreshErr] = useState<string | null>(null);
	const page = useRoomPage(server, setServer, room.server);

	const back = () =>
		from === "room"
			? navigate({ to: "/room/$id", params: { id: room.id } })
			: navigate({ to: "/" });

	const current =
		checked?.server === server.trim() && checked.password === password;
	// A changed server or a typed password must be checked before saving.
	const changed = server.trim() !== room.server || password !== "";
	const needsCheck = changed && !(current && checked.ok);
	// The checked server hosts another seed: never save onto it.
	const seedChanged = current && !checked.ok;

	async function onCheck() {
		// Like setup: resolve what the URL field holds now (no-op if already done).
		const target = (await page.resolve(page.roomUrl)) ?? server;
		const issue = serverError(target);
		setServerErr(issue);
		setError(null);
		setNotice(null);
		if (issue) return;
		setPending(true);
		try {
			const res = await probeRoom({
				server: target.trim(),
				password,
				slot: room.known_slot,
				room_id: room.id,
			});
			const seed = res.ok ? res.value.seed_name : "";
			if (!res.ok) setError(errorText(res.error));
			else if (seed !== room.seed_name) {
				setChecked({ server: target.trim(), password, seed, ok: false });
				setError(m.setup_error_seed_changed());
			} else {
				const names = new Set(res.value.slots.map((s) => s.name));
				setSlots(res.value.slots);
				setTeam(res.value.team);
				setMine(new Set([...mine].filter((n) => names.has(n))));
				setChecked({ server: target.trim(), password, seed, ok: true });
				setNotice(m.edit_checked({ count: res.value.slots.length }));
			}
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setPending(false);
		}
	}

	/** Hosted rooms only: a restarted room gets a new port, read it again from the room page. */
	const roomPage =
		room.web_tracker?.room_id &&
		`${room.web_tracker.base}/room/${room.web_tracker.room_id}`;

	async function onRefresh(url: string) {
		setRefreshErr(null);
		setRefreshing(true);
		try {
			const res = await resolveRoomPage(url);
			if (!res.ok) setRefreshErr(PAGE_ERROR[res.error]());
			else if (!res.value.server) setRefreshErr(m.edit_refresh_no_port());
			else page.fill(res.value.server);
		} catch {
			setRefreshErr(PAGE_ERROR.Unreachable());
		} finally {
			setRefreshing(false);
		}
	}

	async function onSave(e: FormEvent) {
		e.preventDefault();
		if (needsCheck || seedChanged || mine.size === 0) return;
		const change: PasswordChange = clearPassword
			? { kind: "Clear" }
			: password
				? { kind: "Set", detail: password }
				: { kind: "Keep" };
		setError(null);
		setPending(true);
		try {
			const res = await updateRoom(room.id, {
				name: name.trim() || room.seed_name,
				server: server.trim(),
				password: change,
				known_slot: room.known_slot,
				// The seed the current check found, so Rust's SeedChanged guard checks it too.
				seed_name: current ? checked.seed : room.seed_name,
				my_slots: slots.filter((s) => mine.has(s.name)).map((s) => s.name),
				slots,
				// An empty URL field keeps the room's tracker.
				web_tracker: page.page?.web_tracker ?? room.web_tracker,
				team,
			});
			if (!res.ok) {
				setError(errorText(res.error));
				return;
			}
			// The sidebar shows the room's name and games, and no event may come.
			await loadOverview().catch(() => {});
			if (res.value.keyring_unavailable) setSaved(true);
			else await back();
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setPending(false);
		}
	}

	if (saved)
		return (
			<main className="mx-auto max-w-3xl space-y-4 p-4">
				<p
					role="alert"
					className="flex items-center gap-2 rounded border border-warn bg-panel p-3 text-sm"
				>
					<TriangleAlert aria-hidden size={16} />
					{m.edit_keyring_warning()}
				</p>
				<button type="button" onClick={back} className={primary}>
					{m.edit_done()}
				</button>
			</main>
		);

	return (
		<main className="mx-auto max-w-3xl p-4">
			<h2 className="mb-4 text-xl font-semibold">
				{m.edit_heading({ name: room.name })}
			</h2>
			<form noValidate onSubmit={onSave} className="space-y-4">
				<div>
					<label htmlFor="name" className="block text-sm font-medium">
						{m.setup_name()}
					</label>
					<input
						id="name"
						value={name}
						onChange={(e) => setName(e.target.value)}
						placeholder={room.seed_name}
						className={input}
					/>
				</div>
				<RoomUrlField room={page} />
				<ServerField
					value={server}
					onChange={setServer}
					error={serverErr}
					autoFilled={page.autoFilled}
				/>
				{roomPage && (
					<div>
						<button
							type="button"
							onClick={() => onRefresh(roomPage)}
							disabled={refreshing}
							aria-busy={refreshing}
							aria-describedby={refreshErr ? "refresh-error" : undefined}
							className={secondary}
						>
							{m.edit_refresh_port()}
						</button>
						<div aria-live="polite">
							<FieldError id="refresh-error" text={refreshErr} />
						</div>
					</div>
				)}
				<div>
					<PasswordField
						value={password}
						onChange={setPassword}
						placeholder={m.edit_password_unchanged()}
						disabled={clearPassword}
					/>
					{room.has_password && (
						<label className="mt-2 flex items-center gap-2 text-sm">
							<input
								type="checkbox"
								checked={clearPassword}
								disabled={password !== ""}
								onChange={(e) => setClearPassword(e.target.checked)}
							/>
							{m.edit_password_clear()}
						</label>
					)}
				</div>
				<div className="space-y-2">
					<button
						type="button"
						onClick={onCheck}
						disabled={pending}
						aria-busy={pending}
						className={secondary}
					>
						{pending ? m.edit_checking() : m.edit_check()}
					</button>
					<p aria-live="polite" className="text-sm text-dim">
						{notice}
					</p>
				</div>
				<SlotChecklist
					slots={slots}
					seed={room.seed_name}
					webTracker={!!(page.page ?? room.web_tracker)}
					mine={mine}
					onChange={setMine}
				/>
				<Alert text={error} />
				{needsCheck && (
					<p id="check-needed" className="text-sm text-dim">
						{m.edit_check_needed()}
					</p>
				)}
				<div className="flex gap-2">
					<button type="button" onClick={back} className={secondary}>
						{m.edit_cancel()}
					</button>
					<button
						type="submit"
						disabled={pending || needsCheck || seedChanged || mine.size === 0}
						aria-busy={pending}
						aria-describedby={needsCheck ? "check-needed" : undefined}
						className={primary}
					>
						{pending ? m.setup_saving() : m.edit_save()}
					</button>
				</div>
			</form>
		</main>
	);
}

/** `from=room`: Save and Cancel return to the overview, else to the room list. */
export function validateEditSearch(search: Record<string, unknown>): {
	from?: "room";
} {
	return search.from === "room" ? { from: "room" } : {};
}
