import { useNavigate } from "@tanstack/react-router";
import { TriangleAlert } from "lucide-react";
import { type FormEvent, useState } from "react";
import { z } from "zod";
import {
	type ProbeError,
	probeRoom,
	type RoomProbe,
	type SaveError,
	saveRoom,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";

const button =
	"inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-sm font-medium disabled:opacity-50";
const primary = `${button} bg-neutral-900 text-white hover:bg-neutral-700`;
const secondary = `${button} border border-neutral-300 hover:bg-neutral-100`;
const input = "w-full rounded border border-neutral-300 px-2 py-1.5";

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

function errorText(e: ProbeError | SaveError): string {
	switch (e.kind) {
		case "WrongPassword":
			return m.setup_error_wrong_password();
		case "UnknownSlot":
			return m.setup_error_unknown_slot();
		case "Unreachable":
			return m.setup_error_unreachable();
		case "SecretStoreUnavailable":
			return m.setup_error_keyring();
		case "Other":
			return m.setup_error_other({ detail: e.detail });
	}
}

function FieldError({ id, text }: { id: string; text: string | null }) {
	return text ? (
		<p id={id} className="mt-1 text-sm text-red-700">
			{text}
		</p>
	) : null;
}

function Alert({ text }: { text: string | null }) {
	return text ? (
		<p
			role="alert"
			className="flex items-center gap-2 rounded border border-red-300 bg-red-50 p-3 text-sm"
		>
			<TriangleAlert aria-hidden size={16} />
			{text}
		</p>
	) : null;
}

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

	async function onProbe(e: FormEvent) {
		e.preventDefault();
		const issue = serverIssue(server);
		const next = {
			server: issue && ISSUE[issue](),
			slot: slot.trim() ? null : m.setup_required(),
		};
		setErrors(next);
		setError(null);
		if (next.server || next.slot) return;
		setPending(true);
		try {
			const res = await probeRoom({
				server: server.trim(),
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

	function toggle(slotName: string, on: boolean) {
		const next = new Set(mine);
		if (on) next.add(slotName);
		else next.delete(slotName);
		setMine(next);
	}

	return (
		<main className="mx-auto max-w-3xl p-4">
			<h2 className="mb-4 text-xl font-semibold">{m.setup_heading()}</h2>
			{!probe ? (
				<form noValidate onSubmit={onProbe} className="space-y-4">
					<div>
						<label htmlFor="server" className="block text-sm font-medium">
							{m.setup_server()}
						</label>
						<input
							id="server"
							value={server}
							onChange={(e) => setServer(e.target.value)}
							placeholder="archipelago.gg:38281"
							aria-invalid={!!errors.server}
							aria-describedby={errors.server ? "server-error" : undefined}
							className={`${input} font-mono`}
						/>
						<FieldError id="server-error" text={errors.server} />
					</div>
					<div>
						<label htmlFor="password" className="block text-sm font-medium">
							{m.setup_password()}
						</label>
						<input
							id="password"
							type="password"
							autoComplete="off"
							value={password}
							onChange={(e) => setPassword(e.target.value)}
							className={input}
						/>
					</div>
					<div>
						<label htmlFor="slot" className="block text-sm font-medium">
							{m.setup_slot()}
						</label>
						<input
							id="slot"
							value={slot}
							onChange={(e) => setSlot(e.target.value)}
							aria-invalid={!!errors.slot}
							aria-describedby={errors.slot ? "slot-error" : undefined}
							className={input}
						/>
						<FieldError id="slot-error" text={errors.slot} />
					</div>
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
					<fieldset>
						<legend className="font-medium">{m.setup_slots_legend()}</legend>
						<p className="mb-2 text-sm text-neutral-600">
							{m.setup_slots_hint({
								count: probe.slots.length,
								seed: probe.seed_name,
							})}
						</p>
						<ul className="divide-y divide-neutral-200 rounded border border-neutral-200">
							{probe.slots.map((s) => (
								<li key={s.slot}>
									<label className="flex items-center gap-3 p-2">
										<input
											type="checkbox"
											checked={mine.has(s.name)}
											onChange={(e) => toggle(s.name, e.target.checked)}
										/>
										<span className="font-medium">{s.name}</span>
										<span className="text-sm text-neutral-600">{s.game}</span>
									</label>
								</li>
							))}
						</ul>
					</fieldset>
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
