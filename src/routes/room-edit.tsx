import {
	getRouteApi,
	Link,
	useNavigate,
	useRouter,
} from "@tanstack/react-router";
import { ChevronRight, TriangleAlert } from "lucide-react";
import {
	type FormEvent,
	useDeferredValue,
	useEffect,
	useRef,
	useState,
} from "react";
import {
	type PasswordChange,
	type ProbeSlot,
	probeRoom,
	type RoomEdit,
	resolveRoomPage,
	updateRoom,
} from "../ipc.ts";
import { fold } from "../jump.ts";
import { loadOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { PageHeader } from "../ui.tsx";
import { DeleteRoom } from "./delete-room.tsx";
import {
	Alert,
	bar,
	Field,
	FieldError,
	fieldErrors,
	input,
	MANY,
	PAGE_ERROR,
	primary,
	RoomUrlField,
	ServerField,
	secondary,
	serverError,
	serverHost,
	submit,
	useBack,
	useErrors,
	useRoomPage,
} from "./room-form.tsx";

const route = getRouteApi("/room/$id/edit");
const main = "max-w-5xl space-y-4.5 p-4 leading-5.5";
const waiting = "aria-disabled:opacity-50";

export function RoomEditScreen() {
	const room = route.useLoaderData();
	if (room) return <EditForm key={room.id} room={room} />;
	return (
		<main className={main}>
			<PageHeader title={m.edit_gone_heading()} />
			<p className="text-dim">{m.edit_gone_body()}</p>
			<Link to="/" className={primary}>
				{m.rooms_back()}
			</Link>
		</main>
	);
}

function EditForm({ room }: { room: RoomEdit }) {
	const router = useRouter();
	const navigate = useNavigate();
	const back = useBack();
	const [name, setName] = useState(room.name);
	const [server, setServer] = useState(room.server);
	const [password, setPassword] = useState("");
	const [clearPassword, setClearPassword] = useState(false);
	/** The room's players, as saved or as last checked. */
	const [players, setPlayers] = useState({
		slots: room.slots,
		team: room.team,
	});
	const [mine, setMine] = useState(() => new Set(room.my_slots));
	const [errors, setErrors] = useErrors();
	/** Stays set once saved, so that nothing is sent twice while the page leaves. */
	const [pending, setPending] = useState<"check" | "save" | null>(null);
	const [refreshing, setRefreshing] = useState(false);
	const [refreshErr, setRefreshErr] = useState<string | null>(null);
	const [deleting, setDeleting] = useState<RoomEdit | null>(null);
	/** Saved or deleted, but its password is still in the keyring; then where to go. */
	const [warning, setWarning] = useState<{
		text: string;
		leave: () => unknown;
	} | null>(null);
	const page = useRoomPage(server, setServer, room.server);
	const busy = !!pending || refreshing;

	/** Hosted rooms only: a restarted room gets a new port, read it again from the room page. */
	const tracker = room.web_tracker;
	const roomPage =
		tracker?.room_id && `${tracker.base}/room/${tracker.room_id}`;

	async function onRefresh(url: string) {
		if (busy) return;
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
		if (busy || mine.size === 0) return;
		const entry = router.latestLocation.state.__TSR_key;
		/** You went to another page: this one no longer decides where you are. */
		const left = () => router.latestLocation.state.__TSR_key !== entry;
		setErrors({});
		setPending("save");
		let saved = false;
		try {
			// Enter in the link field skips its blur, and a click may not wait for it.
			const link = await page.resolve(page.roomUrl);
			if (left()) return;
			if (page.roomUrl.trim() && !link.page) {
				// It says why itself. Saving would lose the link without a word.
				document.getElementById("room-url")?.focus();
				return;
			}
			const to = link.server.trim();
			let { slots, team } = players;
			let seed_name = room.seed_name;
			if (to !== room.server || password || clearPassword) {
				const issue = serverError(to);
				if (issue) {
					setErrors({ server: issue });
					return;
				}
				// Rust never sends the saved password to another host, and saving must not either.
				if (
					room.has_password &&
					!password &&
					!clearPassword &&
					serverHost(to) !== serverHost(room.server)
				) {
					setErrors({ password: m.edit_password_other_server() });
					return;
				}
				setPending("check");
				const res = await probeRoom({
					server: to,
					password,
					slot: room.known_slot,
					// With it and no password typed, Rust checks with the saved one.
					room_id: clearPassword ? undefined : room.id,
				});
				if (left()) return;
				if (!res.ok) {
					setErrors(
						res.error.kind === "UnknownSlot"
							? { form: m.edit_games_gone({ names: room.known_slot }) }
							: fieldErrors(res.error),
					);
					return;
				}
				if (res.value.seed_name !== room.seed_name) {
					setErrors(fieldErrors({ kind: "SeedChanged" }));
					return;
				}
				const names = new Set(res.value.slots.map((s) => s.name));
				const gone = [...mine].filter((n) => !names.has(n));
				if (gone.length) {
					setPlayers(res.value);
					setMine(new Set([...mine].filter((n) => names.has(n))));
					setErrors({ form: m.edit_games_gone({ names: gone.join(", ") }) });
					return;
				}
				({ slots, team, seed_name } = res.value);
				setPending("save");
			}
			const change: PasswordChange = clearPassword
				? { kind: "Clear" }
				: password
					? { kind: "Set", detail: password }
					: { kind: "Keep" };
			const res = await updateRoom(room.id, {
				name: name.trim() || room.seed_name,
				server: to,
				password: change,
				known_slot: room.known_slot,
				seed_name,
				my_slots: slots.filter((s) => mine.has(s.name)).map((s) => s.name),
				slots,
				// An empty link field keeps the room's tracker.
				web_tracker: link.page?.web_tracker ?? room.web_tracker,
				team,
			});
			if (!res.ok) {
				setErrors(fieldErrors(res.error));
				return;
			}
			saved = true;
			// The sidebar shows the room's name and games, and no event may come.
			await loadOverview().catch((e) => console.warn("overview failed", e));
			// The list of rooms may be the page now.
			if (left()) await router.invalidate();
			else if (res.value.keyring_unavailable)
				setWarning({ text: m.edit_keyring_warning(), leave: back });
			else await back();
		} catch {
			setErrors({ form: m.setup_error_unexpected() });
		} finally {
			if (!saved) setPending(null);
		}
	}

	if (warning) return <Warning name={room.name} {...warning} />;

	const none = mine.size === 0;
	return (
		<main className={main}>
			<PageHeader title={m.edit_heading({ name: room.name })} />
			<form noValidate onSubmit={onSave} className="space-y-5">
				<div className="grid grid-cols-2 gap-x-7 gap-y-5 tight:grid-cols-1">
					<Field
						id="name"
						label={m.setup_name()}
						value={name}
						onChange={(e) => setName(e.target.value)}
						placeholder={room.seed_name}
					/>
					<Field
						id="password"
						type="password"
						autoComplete="off"
						label={m.setup_password()}
						error={errors.password}
						value={password}
						onChange={(e) => setPassword(e.target.value)}
						placeholder={
							clearPassword
								? m.edit_password_removed()
								: room.has_password
									? m.edit_password_unchanged()
									: undefined
						}
						disabled={clearPassword}
						action={
							room.has_password && (
								<button
									type="button"
									aria-label={
										clearPassword
											? m.edit_password_restore()
											: m.edit_password_clear()
									}
									disabled={password !== ""}
									onClick={() => {
										setClearPassword(!clearPassword);
										setErrors({});
									}}
									className={secondary}
								>
									{clearPassword
										? m.edit_password_keep()
										: m.edit_password_remove()}
								</button>
							)
						}
					/>
					<RoomUrlField
						room={page}
						hint={tracker ? m.edit_url_hint_saved() : m.edit_url_hint()}
						placeholder={
							roomPage ||
							(tracker
								? `${tracker.base}/tracker/${tracker.tracker_id}`
								: undefined)
						}
					/>
					<div>
						<ServerField
							value={server}
							onChange={setServer}
							error={errors.server ?? null}
							autoFilled={page.autoFilled}
							hint={m.edit_server_hint()}
							action={
								roomPage && (
									<button
										type="button"
										onClick={() => onRefresh(roomPage)}
										aria-disabled={busy}
										aria-describedby={refreshErr ? "refresh-error" : undefined}
										className={`${secondary} shrink-0 ${waiting}`}
									>
										{m.edit_refresh_port()}
									</button>
								)
							}
						/>
						<div aria-live="polite">
							<FieldError id="refresh-error" text={refreshErr} />
						</div>
					</div>
				</div>
				<Games
					slots={players.slots}
					saved={room.my_slots}
					webTracker={!!(page.page ?? tracker)}
					mine={mine}
					onChange={setMine}
				/>
				<div className={bar}>
					<Alert text={errors.form ?? null} />
					<p id="no-games" role="status" className="text-warn empty:absolute">
						{none && m.edit_games_none()}
					</p>
					<div className="flex flex-wrap gap-2">
						<button
							type="submit"
							aria-disabled={busy || none}
							aria-describedby={none ? "no-games" : undefined}
							className={submit}
						>
							{pending === "check"
								? m.edit_checking()
								: pending
									? m.setup_saving()
									: m.edit_save()}
						</button>
						<button type="button" onClick={back} className={secondary}>
							{m.edit_cancel()}
						</button>
						<button
							type="button"
							aria-disabled={busy}
							onClick={() => !busy && setDeleting(room)}
							className={`${secondary} ml-auto text-danger ${waiting}`}
						>
							{m.edit_delete()}
						</button>
					</div>
				</div>
			</form>
			<DeleteRoom
				room={deleting}
				onClose={() => setDeleting(null)}
				onDeleted={(text) => {
					const leave = () => navigate({ to: "/" });
					if (text) setWarning({ text, leave });
					else leave();
				}}
			/>
		</main>
	);
}

/** What went wrong with the keyring after the room was saved or deleted. */
function Warning(props: { name: string; text: string; leave: () => unknown }) {
	const page = useRef<HTMLElement>(null);
	// Not the button: a second Enter would close it unread.
	useEffect(() => page.current?.focus(), []);
	return (
		<main ref={page} tabIndex={-1} className={`${main} outline-none`}>
			<PageHeader title={props.name} />
			<p
				role="alert"
				className="flex items-center gap-2 rounded border border-warn bg-panel p-3"
			>
				<TriangleAlert aria-hidden size={16} className="shrink-0" />
				{props.text}
			</p>
			<button type="button" onClick={props.leave} className={primary}>
				{m.edit_done()}
			</button>
		</main>
	);
}

/** The players to tick: the games `saved` as yours, then everyone else. Ticking moves none. */
function Games(props: {
	slots: ProbeSlot[];
	saved: string[];
	/** How the others are followed. */
	webTracker: boolean;
	mine: Set<string>;
	onChange: (mine: Set<string>) => void;
}) {
	const { slots, saved, mine } = props;
	const [filter, setFilter] = useState("");
	const query = fold(useDeferredValue(filter).trim());
	const others = slots.filter((s) => !saved.includes(s.name));
	const rows = others.filter((s) =>
		fold(`${s.name}\n${s.game}`).includes(query),
	);

	function toggle(slotName: string, on: boolean) {
		const next = new Set(mine);
		if (on) next.add(slotName);
		else next.delete(slotName);
		props.onChange(next);
	}

	const list = (slots: ProbeSlot[]) => (
		<ul className="grid grid-cols-2 gap-x-7 gap-y-0.5 tight:grid-cols-1">
			{slots.map((s) => (
				<li key={s.slot}>
					<label className="flex min-h-10 items-center gap-2.5">
						<input
							type="checkbox"
							checked={mine.has(s.name)}
							onChange={(e) => toggle(s.name, e.target.checked)}
							// Tab brings it above the buttons, not under them.
							className="size-4.5 shrink-0 scroll-mb-24"
						/>
						<span className="min-w-0 wrap-anywhere">
							{s.name} <span className="text-sm text-dim">{s.game}</span>
						</span>
					</label>
				</li>
			))}
		</ul>
	);

	return (
		<fieldset>
			<legend className="mb-1.5 font-semibold">{m.sidebar_games()}</legend>
			{list(slots.filter((s) => saved.includes(s.name)))}
			{others.length > 0 && (
				<details className="group mt-1.5">
					<summary className="flex min-h-10 cursor-pointer list-none scroll-mb-24 items-center gap-1.5 rounded text-accent underline">
						<ChevronRight
							aria-hidden
							size={16}
							className="shrink-0 group-open:rotate-90"
						/>
						{m.edit_others({ count: others.length })}
					</summary>
					<p className="mb-2 text-sm text-dim">
						{props.webTracker
							? m.setup_others_web_tracker()
							: m.setup_others_connections()}
					</p>
					{others.length > MANY && (
						<input
							type="search"
							autoComplete="off"
							aria-label={m.setup_players_filter()}
							placeholder={m.setup_players_filter()}
							value={filter}
							onChange={(e) => setFilter(e.target.value)}
							// Not a field of the form, which Enter would send.
							onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
							className={`${input} mb-2 max-w-105`}
						/>
					)}
					{list(rows)}
					<p role="status" className="text-dim empty:absolute">
						{rows.length === 0 && m.setup_players_filter_empty()}
					</p>
				</details>
			)}
		</fieldset>
	);
}
