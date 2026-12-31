import { useNavigate } from "@tanstack/react-router";
import {
	type FormEvent,
	useDeferredValue,
	useEffect,
	useRef,
	useState,
} from "react";
import {
	type ProbeError,
	type ProbeSlot,
	probeRoom,
	type RoomProbe,
	saveRoom,
} from "../ipc.ts";
import { fold } from "../jump.ts";
import { m } from "../paraglide/messages.js";
import { Crystal } from "../shell/Sidebar.tsx";
import { head, Table } from "./room.tsx";
import {
	Alert,
	errorText,
	Field,
	input,
	primary,
	RoomUrlField,
	ServerField,
	secondary,
	serverError,
	useBack,
	useRoomPage,
} from "./room-form.tsx";

/** The fields an error can be about, in the page's order. */
const FIELDS = ["server", "password", "slot"] as const;
/** `form`: about none of them. */
type Errors = { [f in (typeof FIELDS)[number] | "form"]?: string | null };

const FIELD_OF: { [k in ProbeError["kind"]]?: keyof Errors } = {
	Unreachable: "server",
	WrongPassword: "password",
	UnknownSlot: "slot",
};

/** From this many players on, the list gets a filter: it no longer fits a window. */
const MANY = 20;

const submit = `${primary} aria-disabled:cursor-not-allowed aria-disabled:opacity-50`;

/** Two steps at one address: find the room, then pick your games in it. */
export function RoomSetup() {
	const navigate = useNavigate();
	const back = useBack();
	const [server, setServer] = useState("");
	const [password, setPassword] = useState("");
	const [slot, setSlot] = useState("");
	const [errors, setErrors] = useState<Errors>({});
	const [pending, setPending] = useState(false);
	/** The room of step 2, and how it was reached: what is saved is what was checked. */
	const [found, setFound] = useState<{
		room: RoomProbe;
		by: { server: string; password: string; slot: string };
	} | null>(null);
	const [mine, setMine] = useState<Set<string>>(new Set());
	const [filter, setFilter] = useState("");
	const [name, setName] = useState("");
	const page = useRoomPage(server, setServer);

	const step = found ? 2 : 1;
	const title = useRef<HTMLHeadingElement>(null);
	const shown = useRef(step);
	useEffect(() => {
		if (shown.current === step) return;
		shown.current = step;
		title.current?.focus();
	}, [step]);

	useEffect(() => {
		const first = FIELDS.find((f) => errors[f]);
		if (first) document.getElementById(first)?.focus();
	}, [errors]);

	async function onProbe(e: FormEvent) {
		e.preventDefault();
		if (pending) return;
		setPending(true);
		setErrors({});
		try {
			// Enter in the link field skips its blur: resolve what it holds now (no-op if already done).
			const target = (await page.resolve(page.roomUrl)) ?? server;
			const missing = {
				server: serverError(target),
				slot: slot.trim() ? null : m.setup_required(),
			};
			if (missing.server || missing.slot) {
				setErrors(missing);
				return;
			}
			const by = { server: target.trim(), password, slot: slot.trim() };
			const res = await probeRoom(by);
			if (res.ok) {
				setFound({ room: res.value, by });
				setMine(new Set([by.slot]));
				setFilter("");
			} else
				setErrors({
					[FIELD_OF[res.error.kind] ?? "form"]: errorText(res.error),
				});
		} catch {
			setErrors({ form: m.setup_error_unexpected() });
		} finally {
			setPending(false);
		}
	}

	async function onSave(e: FormEvent) {
		e.preventDefault();
		if (!found || mine.size === 0 || pending) return;
		const { room, by } = found;
		setErrors({});
		setPending(true);
		try {
			const res = await saveRoom({
				name: name.trim() || room.seed_name,
				server: by.server,
				password: by.password || undefined,
				known_slot: by.slot,
				seed_name: room.seed_name,
				my_slots: room.slots.filter((s) => mine.has(s.name)).map((s) => s.name),
				slots: room.slots,
				web_tracker: page.page?.web_tracker ?? null,
				team: room.team,
			});
			if (res.ok)
				await navigate({ to: "/room/$id", params: { id: res.value } });
			else setErrors({ form: errorText(res.error) });
		} catch {
			setErrors({ form: m.setup_error_unexpected() });
		} finally {
			setPending(false);
		}
	}

	return (
		<div className="flex leading-5.5">
			<Steps current={step} />
			<main className="min-w-0 flex-1 space-y-6 px-16 pt-10 pb-8 max-lg:px-8">
				<div>
					<h1
						ref={title}
						tabIndex={-1}
						className="scroll-mt-10 text-[28px] leading-9 outline-none"
					>
						{found ? m.setup_step_pick() : m.setup_heading()}
					</h1>
					{found && (
						<p className="mt-0.5 max-w-215 text-dim">
							{m.setup_players_hint({ count: found.room.slots.length })}
							<br />
							{page.page
								? m.setup_others_web_tracker()
								: m.setup_others_connections()}
						</p>
					)}
				</div>
				{!found ? (
					<form noValidate onSubmit={onProbe} className="max-w-140 space-y-5.5">
						<RoomUrlField room={page} />
						<ServerField
							value={server}
							onChange={setServer}
							error={errors.server ?? null}
							autoFilled={page.autoFilled}
						/>
						<Field
							id="password"
							type="password"
							autoComplete="off"
							label={m.setup_password()}
							hint={m.setup_password_hint()}
							error={errors.password}
							value={password}
							onChange={(e) => setPassword(e.target.value)}
						/>
						<Field
							id="slot"
							label={m.setup_slot()}
							hint={m.setup_slot_hint()}
							error={errors.slot}
							placeholder="Gravi_Emerald"
							value={slot}
							onChange={(e) => setSlot(e.target.value)}
						/>
						<Alert text={errors.form ?? null} />
						<div className="flex flex-wrap gap-2">
							<button type="submit" aria-disabled={pending} className={submit}>
								{pending ? m.setup_probing() : m.setup_probe()}
							</button>
							<button type="button" onClick={back} className={secondary}>
								{m.edit_cancel()}
							</button>
						</div>
					</form>
				) : (
					<div className="max-w-215 space-y-4">
						{/* Outside the form, which Enter would send. */}
						{found.room.slots.length > MANY && (
							<input
								type="search"
								autoComplete="off"
								aria-label={m.setup_players_filter()}
								placeholder={m.setup_players_filter()}
								value={filter}
								onChange={(e) => setFilter(e.target.value)}
								className={`${input} max-w-105`}
							/>
						)}
						<form onSubmit={onSave} className="space-y-4">
							<Players
								slots={found.room.slots}
								filter={filter}
								mine={mine}
								onChange={setMine}
							/>
							<div className="max-w-105">
								<Field
									id="name"
									label={m.setup_name()}
									placeholder={found.room.seed_name}
									value={name}
									onChange={(e) => setName(e.target.value)}
								/>
							</div>
							{/* Always in view: a room can have hundreds of players. */}
							<div className="sticky bottom-0 -mb-3 space-y-3 bg-page py-3">
								<Alert text={errors.form ?? null} />
								<div className="flex flex-wrap gap-2">
									<button
										type="button"
										// The room is being saved: too late to change it.
										aria-disabled={pending}
										onClick={() => {
											if (pending) return;
											setFound(null);
											setErrors({});
										}}
										className={`${secondary} aria-disabled:opacity-50`}
									>
										{m.setup_back()}
									</button>
									<button
										type="submit"
										aria-disabled={pending || mine.size === 0}
										className={submit}
									>
										{pending
											? m.setup_saving()
											: mine.size
												? m.setup_save({ count: mine.size })
												: m.setup_save_none()}
									</button>
								</div>
							</div>
						</form>
					</div>
				)}
			</main>
		</div>
	);
}

/** The left side: what the app is, and the two steps. It stays while the page scrolls. */
function Steps({ current }: { current: number }) {
	return (
		<aside className="sticky top-0 flex h-screen w-85 shrink-0 flex-col gap-7 overflow-y-auto bg-deep px-12 py-11 max-lg:w-60 max-lg:px-6">
			<Crystal className="h-24.5 w-21" />
			<div>
				<p className="font-heading text-3xl leading-9.5 font-semibold">
					{m.app_title()}
				</p>
				<p className="mt-2 text-dim">{m.setup_tagline()}</p>
			</div>
			<ol className="mt-3 space-y-3.5">
				{[m.setup_step_find(), m.setup_step_pick()].map((text, i) => (
					<li
						key={text}
						aria-current={i + 1 === current ? "step" : undefined}
						className="group flex items-center gap-3 text-dim aria-[current=step]:font-semibold aria-[current=step]:text-ink"
					>
						<span className="grid size-7 shrink-0 place-items-center rounded-full bg-raised text-sm text-ink group-aria-[current=step]:bg-accent group-aria-[current=step]:text-deep">
							{i + 1}
						</span>
						{text}
					</li>
				))}
			</ol>
		</aside>
	);
}

/** Every player of the room, with a box to tick for yours. `filter` only hides: ticks stay. */
function Players(props: {
	slots: ProbeSlot[];
	filter: string;
	mine: Set<string>;
	onChange: (mine: Set<string>) => void;
}) {
	const { slots, mine } = props;
	const query = fold(useDeferredValue(props.filter).trim());
	const rows = slots.filter((s) =>
		fold(`${s.name}\n${s.game}`).includes(query),
	);

	function toggle(slotName: string, on: boolean) {
		const next = new Set(mine);
		if (on) next.add(slotName);
		else next.delete(slotName);
		props.onChange(next);
	}

	return (
		<div>
			<Table
				caption={m.setup_players()}
				headers={
					<>
						<th scope="col" className={`${head} w-2/5`}>
							{m.setup_col_player()}
						</th>
						<th scope="col" className={head}>
							{m.overview_col_game()}
						</th>
					</>
				}
			>
				{rows.map((s) => (
					<tr key={s.slot}>
						<th scope="row" className="px-2.5 text-left font-normal">
							<label className="flex min-h-10 items-center gap-2.5">
								<input
									type="checkbox"
									checked={mine.has(s.name)}
									aria-describedby={`game-${s.slot}`}
									onChange={(e) => toggle(s.name, e.target.checked)}
									// Tab brings it above the buttons, not under them.
									className="size-4.5 shrink-0 scroll-mb-24"
								/>
								{s.name}
							</label>
						</th>
						<td
							id={`game-${s.slot}`}
							className={`px-2.5 ${mine.has(s.name) ? "" : "text-dim"}`}
						>
							{s.game}
						</td>
					</tr>
				))}
			</Table>
			<p role="status" className="px-2.5 pt-2 text-dim empty:absolute">
				{rows.length === 0 && m.setup_players_filter_empty()}
			</p>
		</div>
	);
}
