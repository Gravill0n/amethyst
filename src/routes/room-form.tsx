import { TriangleAlert } from "lucide-react";
import { useRef, useState } from "react";
import { z } from "zod";
import {
	type ProbeError,
	type ProbeSlot,
	type RoomPage,
	resolveRoomPage,
	type SaveError,
	type WebTrackerError,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";

export const button =
	"inline-flex min-h-11 items-center gap-2 rounded-lg px-4 disabled:opacity-50";
export const primary = `${button} bg-accent font-bold text-deep hover:bg-accent/90`;
export const secondary = `${button} border border-line hover:bg-raised`;
/** A small dialog. */
export const modal =
	"m-auto w-110 rounded-xl border border-line bg-panel px-6 pt-5 pb-6 leading-5.5 text-ink backdrop:bg-deep/75";
export const input = "w-full rounded border border-line bg-deep px-2 py-1.5";

// `host:port` or `ws(s)://host:port`; the host may be a bracketed IPv6 address.
const SERVER_RE = /^(?:wss?:\/\/)?(?:[^\s/:[\]]+|\[[0-9a-fA-F:.]+\]):(\d+)\/?$/;
const Server = z
	.string()
	.trim()
	.min(1, "required")
	.regex(SERVER_RE, "format")
	.refine((s) => {
		const port = SERVER_RE.exec(s);
		return !port || (Number(port[1]) >= 1 && Number(port[1]) <= 65535);
	}, "port");

type Issue = "required" | "format" | "port";

/** Why `value` isn't a usable server address, or null if it is. */
export function serverIssue(value: string): Issue | null {
	const res = Server.safeParse(value);
	return res.success ? null : (res.error.issues[0].message as Issue);
}

const ISSUE: Record<Issue, () => string> = {
	required: m.setup_required,
	format: m.setup_server_invalid,
	port: m.setup_port_invalid,
};

/** The localized `serverIssue`, or null. */
export function serverError(value: string): string | null {
	const issue = serverIssue(value);
	return issue && ISSUE[issue]();
}

export function errorText(e: ProbeError | SaveError): string {
	switch (e.kind) {
		case "WrongPassword":
			return m.setup_error_wrong_password();
		case "UnknownSlot":
			return m.setup_error_unknown_slot();
		case "Unreachable":
			return m.setup_error_unreachable();
		case "SecretStoreUnavailable":
			return m.setup_error_keyring();
		case "SeedChanged":
			return m.setup_error_seed_changed();
		case "Other":
			return m.setup_error_other({ detail: e.detail });
	}
}

export const PAGE_ERROR: Record<WebTrackerError, () => string> = {
	InvalidUrl: m.setup_room_url_invalid,
	NotFound: m.setup_room_url_not_found,
	Unreachable: m.setup_room_url_unreachable,
};

export function FieldError({ id, text }: { id: string; text: string | null }) {
	return text ? (
		<p id={id} className="mt-1 text-sm text-danger">
			{text}
		</p>
	) : null;
}

export function Alert({ text }: { text: string | null }) {
	return text ? (
		<p
			role="alert"
			className="flex items-center gap-2 rounded border border-danger bg-panel p-3 text-sm"
		>
			<TriangleAlert aria-hidden size={16} className="shrink-0" />
			{text}
		</p>
	) : null;
}

/**
 * The room page URL and what it resolved to. Resolving fills `server` when the
 * field is empty, still holds a previous fill, or still holds `saved` (the edit
 * screen's stored server).
 */
export function useRoomPage(
	server: string,
	setServer: (s: string) => void,
	saved = "",
) {
	const [roomUrl, setRoomUrl] = useState("");
	const [page, setPage] = useState<RoomPage | null>(null);
	const [pageError, setPageError] = useState<WebTrackerError | null>(null);
	/** Bumped per resolve: only the latest one may land. */
	const resolveSeq = useRef(0);
	const lastResolved = useRef("");
	/** The server value last filled from the room page; the note shows while the field still holds it. */
	const autoServer = useRef<string | null>(null);

	/** Resolves the room page; returns the server it filled, if any. */
	async function resolve(raw: string): Promise<string | null> {
		const url = raw.trim();
		if (url === lastResolved.current) return null;
		lastResolved.current = url;
		const seq = ++resolveSeq.current;
		setPage(null);
		setPageError(null);
		if (!url) return null;
		let res: Awaited<ReturnType<typeof resolveRoomPage>>;
		try {
			res = await resolveRoomPage(url);
		} catch {
			res = { ok: false, error: "Unreachable" };
		}
		if (seq !== resolveSeq.current) return null;
		if (!res.ok) {
			setPageError(res.error);
			return null;
		}
		setPage(res.value);
		const filled = res.value.server;
		// Never overwrite what the user typed: only an empty or auto-filled field.
		if (
			!filled ||
			(server.trim() && server !== autoServer.current && server !== saved)
		)
			return null;
		autoServer.current = filled;
		setServer(filled);
		return filled;
	}

	/** Fills `server` on request, overwriting it, with the room page note. */
	function fill(value: string) {
		autoServer.current = value;
		setServer(value);
	}

	const autoFilled = !!server && server === autoServer.current;
	return { roomUrl, setRoomUrl, page, pageError, resolve, fill, autoFilled };
}

export type RoomPageState = ReturnType<typeof useRoomPage>;

export function RoomUrlField({ room }: { room: RoomPageState }) {
	const { roomUrl, setRoomUrl, pageError, resolve } = room;
	return (
		<div>
			<label htmlFor="room-url" className="block text-sm font-medium">
				{m.setup_room_url()}
			</label>
			<input
				id="room-url"
				type="url"
				value={roomUrl}
				onChange={(e) => {
					setRoomUrl(e.target.value);
					if (!e.target.value.trim()) void resolve("");
				}}
				onPaste={(e) => void resolve(e.clipboardData.getData("text"))}
				onBlur={(e) => void resolve(e.target.value)}
				placeholder="https://archipelago.gg/room/…"
				aria-invalid={!!pageError}
				aria-describedby={
					pageError ? "room-url-hint room-url-error" : "room-url-hint"
				}
				className={`${input} font-mono`}
			/>
			<p id="room-url-hint" className="mt-1 text-sm text-dim">
				{m.setup_room_url_hint()}
			</p>
			<div aria-live="polite">
				<FieldError
					id="room-url-error"
					text={pageError && PAGE_ERROR[pageError]()}
				/>
			</div>
		</div>
	);
}

export function ServerField({
	value,
	onChange,
	error,
	autoFilled,
}: {
	value: string;
	onChange: (v: string) => void;
	error: string | null;
	autoFilled: boolean;
}) {
	return (
		<div>
			<label htmlFor="server" className="block text-sm font-medium">
				{m.setup_server()}
			</label>
			<input
				id="server"
				value={value}
				onChange={(e) => onChange(e.target.value)}
				placeholder="archipelago.gg:38281"
				aria-invalid={!!error}
				aria-describedby={
					[error && "server-error", autoFilled && "server-filled"]
						.filter(Boolean)
						.join(" ") || undefined
				}
				className={`${input} font-mono`}
			/>
			{autoFilled && (
				<p id="server-filled" className="mt-1 text-sm text-dim">
					{m.setup_server_filled()}
				</p>
			)}
			<FieldError id="server-error" text={error} />
		</div>
	);
}

export function PasswordField({
	value,
	onChange,
	placeholder,
	disabled,
}: {
	value: string;
	onChange: (v: string) => void;
	placeholder?: string;
	disabled?: boolean;
}) {
	return (
		<div>
			<label htmlFor="password" className="block text-sm font-medium">
				{m.setup_password()}
			</label>
			<input
				id="password"
				type="password"
				autoComplete="off"
				value={value}
				onChange={(e) => onChange(e.target.value)}
				placeholder={placeholder}
				disabled={disabled}
				className={input}
			/>
		</div>
	);
}

export function SlotField({
	value,
	onChange,
	error,
}: {
	value: string;
	onChange: (v: string) => void;
	error: string | null;
}) {
	return (
		<div>
			<label htmlFor="slot" className="block text-sm font-medium">
				{m.setup_slot()}
			</label>
			<input
				id="slot"
				value={value}
				onChange={(e) => onChange(e.target.value)}
				aria-invalid={!!error}
				aria-describedby={error ? "slot-error" : undefined}
				className={input}
			/>
			<FieldError id="slot-error" text={error} />
		</div>
	);
}

/** The "which slots are mine" checklist; `webTracker` picks how others are followed. */
export function SlotChecklist({
	slots,
	seed,
	webTracker,
	mine,
	onChange,
}: {
	slots: ProbeSlot[];
	seed: string;
	webTracker: boolean;
	mine: Set<string>;
	onChange: (mine: Set<string>) => void;
}) {
	function toggle(slotName: string, on: boolean) {
		const next = new Set(mine);
		if (on) next.add(slotName);
		else next.delete(slotName);
		onChange(next);
	}

	return (
		<fieldset>
			<legend className="font-medium">{m.setup_slots_legend()}</legend>
			<p className="mb-2 text-sm text-dim">
				{m.setup_slots_hint({ count: slots.length, seed })}
			</p>
			<p className="mb-2 text-sm text-dim">
				{webTracker
					? m.setup_others_web_tracker()
					: m.setup_others_connections()}
			</p>
			<ul className="divide-y divide-raised rounded border border-line">
				{slots.map((s) => (
					<li key={s.slot}>
						<label className="flex items-center gap-3 p-2">
							<input
								type="checkbox"
								checked={mine.has(s.name)}
								onChange={(e) => toggle(s.name, e.target.checked)}
							/>
							<span className="font-medium">{s.name}</span>
							<span className="text-sm text-dim">{s.game}</span>
						</label>
					</li>
				))}
			</ul>
		</fieldset>
	);
}
