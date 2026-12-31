import { useCanGoBack, useNavigate, useRouter } from "@tanstack/react-router";
import { TriangleAlert } from "lucide-react";
import {
	type ComponentProps,
	type ReactNode,
	useEffect,
	useRef,
	useState,
} from "react";
import { z } from "zod";
import {
	type ProbeError,
	type RoomPage,
	resolveRoomPage,
	type SaveError,
	type WebTrackerError,
} from "../ipc.ts";
import { useLeft } from "../leave.ts";
import { m } from "../paraglide/messages.js";

export const button =
	"inline-flex min-h-11 items-center gap-2 rounded-lg px-4 disabled:opacity-50";
export const primary = `${button} bg-accent font-bold text-deep hover:bg-accent/90`;
export const secondary = `${button} border border-line hover:bg-raised`;
/** A small dialog. */
export const modal =
	"m-auto w-110 rounded-xl border border-line bg-panel px-6 pt-5 pb-6 leading-5.5 text-ink backdrop:bg-deep/75";
export const input =
	"h-11 w-full min-w-0 scroll-my-24 rounded-lg border border-line bg-deep px-3";
/** A form's button that keeps the focus while it can't be used. */
export const submit = `${primary} aria-disabled:cursor-not-allowed aria-disabled:opacity-50`;
/** A form's buttons, always in view: a room can have hundreds of players. */
export const bar = "sticky bottom-0 -mb-3 space-y-3 bg-page py-3";

/** From this many players on, a list gets a filter: it no longer fits a window. */
export const MANY = 20;

/** Leaves a form for the page it was opened from. */
export function useBack() {
	const router = useRouter();
	const canGoBack = useCanGoBack();
	const navigate = useNavigate();
	return () => (canGoBack ? router.history.back() : navigate({ to: "/" }));
}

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

/** The host of a usable server address: the saved password is only for the room's own. */
export const serverHost = (server: string) =>
	server
		.trim()
		.replace(/^wss?:\/\//, "")
		.replace(/:\d+\/?$/, "")
		.toLowerCase();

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

/** The fields an error can be about, in the order of the forms. */
const FIELDS = ["server", "password", "slot"] as const;
/** `form`: about none of them. */
export type Errors = {
	[f in (typeof FIELDS)[number] | "form"]?: string | null;
};

const FIELD_OF: { [k in (ProbeError | SaveError)["kind"]]?: keyof Errors } = {
	Unreachable: "server",
	SeedChanged: "server",
	WrongPassword: "password",
	SecretStoreUnavailable: "password",
	UnknownSlot: "slot",
};

/** `e` in words, on the field it is about. */
export const fieldErrors = (e: ProbeError | SaveError): Errors => ({
	[FIELD_OF[e.kind] ?? "form"]: errorText(e),
});

/** A form's errors; setting them moves the focus to the first field with one. */
export function useErrors() {
	const [errors, setErrors] = useState<Errors>({});
	useEffect(() => {
		const first = FIELDS.find((f) => errors[f]);
		if (first) document.getElementById(first)?.focus();
	}, [errors]);
	return [errors, setErrors] as const;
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
	const start = useLeft();
	const [roomUrl, setRoomUrl] = useState("");
	const [page, setPage] = useState<RoomPage | null>(null);
	const [pageError, setPageError] = useState<WebTrackerError | null>(null);
	/** The last link read, or being read. */
	const last = useRef<{ url: string | null; page: Promise<RoomPage | null> }>({
		url: "",
		page: Promise.resolve(null),
	});
	/** The server value last filled from the room page; the note shows while the field still holds it. */
	const autoServer = useRef<string | null>(null);
	/** What the server field holds now, also for a caller that waited for the link. */
	const latest = useRef(server);
	latest.current = server;

	/** Reads the room page, at most once per link: a second call waits for the first. Gives the page,
	 * null without one, and the server to use, filled or not. */
	async function resolve(raw: string) {
		const url = raw.trim();
		if (url !== last.current.url) {
			const reading = { url, page: Promise.resolve<RoomPage | null>(null) };
			last.current = reading;
			reading.page = read(url, () => last.current === reading);
		}
		return { page: await last.current.page, server: latest.current };
	}

	/** For sending the form: `resolve` for the link typed, or null when it can't be read. It says why
	 * itself, and gets the focus: going on would lose it without a word. */
	async function ready() {
		const left = start();
		const link = await resolve(roomUrl);
		if (!roomUrl.trim() || link.page) return link;
		if (!left()) document.getElementById("room-url")?.focus();
		return null;
	}

	/** `current`: only the latest link may land. */
	async function read(url: string, current: () => boolean) {
		setPage(null);
		if (!url) {
			setPageError(null);
			return null;
		}
		let res: Awaited<ReturnType<typeof resolveRoomPage>>;
		try {
			res = await resolveRoomPage(url);
		} catch {
			res = { ok: false, error: "Unreachable" };
		}
		if (!current()) return null;
		// Not before the answer: the page would move under a click on the button, which starts this.
		setPageError(res.ok ? null : res.error);
		if (!res.ok) {
			// The same link may work the next time.
			if (res.error === "Unreachable") last.current.url = null;
			return null;
		}
		setPage(res.value);
		const now = latest.current;
		// Never overwrite what the user typed: only an empty or auto-filled field.
		if (
			res.value.server &&
			(!now.trim() || now === autoServer.current || now === saved)
		)
			fill(res.value.server);
		return res.value;
	}

	/** Fills `server` on request, overwriting it, with the room page note. */
	function fill(value: string) {
		autoServer.current = value;
		latest.current = value;
		setServer(value);
	}

	const autoFilled = !!server && server === autoServer.current;
	return {
		roomUrl,
		setRoomUrl,
		page,
		pageError,
		resolve,
		ready,
		fill,
		autoFilled,
	};
}

export type RoomPageState = ReturnType<typeof useRoomPage>;

/** A field with its label, a hint and an error, which describe it. */
export function Field({
	id,
	label,
	hint,
	error,
	live,
	action,
	...rest
}: {
	id: string;
	label: string;
	hint?: string | false;
	error?: string | null;
	/** Announces an error that comes without a submit, which moves the focus here. */
	live?: boolean;
	/** A button beside the field. */
	action?: ReactNode;
} & ComponentProps<"input">) {
	return (
		<div>
			<label htmlFor={id} className="mb-1.5 block font-semibold">
				{label}
			</label>
			<div className="flex gap-2">
				<input
					id={id}
					aria-invalid={!!error}
					aria-describedby={
						[hint && `${id}-hint`, error && `${id}-error`]
							.filter(Boolean)
							.join(" ") || undefined
					}
					className={input}
					{...rest}
				/>
				{action}
			</div>
			{hint && (
				<p id={`${id}-hint`} className="mt-1.5 text-sm leading-4.75 text-dim">
					{hint}
				</p>
			)}
			<div aria-live={live ? "polite" : undefined}>
				<FieldError id={`${id}-error`} text={error ?? null} />
			</div>
		</div>
	);
}

export function RoomUrlField({
	room,
	hint = m.setup_room_url_hint(),
	placeholder = "https://archipelago.gg/room/…",
}: {
	room: RoomPageState;
	hint?: string;
	placeholder?: string;
}) {
	const { roomUrl, setRoomUrl, pageError, resolve } = room;
	return (
		<Field
			id="room-url"
			type="url"
			label={m.setup_room_url()}
			hint={hint}
			error={pageError && PAGE_ERROR[pageError]()}
			live
			placeholder={placeholder}
			value={roomUrl}
			onChange={(e) => {
				setRoomUrl(e.target.value);
				if (!e.target.value.trim()) void resolve("");
			}}
			onPaste={(e) => void resolve(e.clipboardData.getData("text"))}
			onBlur={(e) => void resolve(e.target.value)}
		/>
	);
}

export function ServerField({
	value,
	onChange,
	error,
	autoFilled,
	hint,
	action,
}: {
	value: string;
	onChange: (v: string) => void;
	error: string | null;
	autoFilled: boolean;
	hint?: string;
	action?: ReactNode;
}) {
	return (
		<Field
			id="server"
			label={m.setup_server()}
			hint={autoFilled ? m.setup_server_filled() : hint}
			action={action}
			error={error}
			placeholder="archipelago.gg:38281"
			value={value}
			onChange={(e) => onChange(e.target.value)}
		/>
	);
}
