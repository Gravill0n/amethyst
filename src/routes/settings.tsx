import {
	getRouteApi,
	useCanGoBack,
	useNavigate,
	useRouter,
} from "@tanstack/react-router";
import { useId, useRef, useState } from "react";
import {
	chooseArchipelago,
	getLogicSetup,
	type LogicSetup,
	type LogicSetupError,
	type Result,
	retryLogic,
	setUpHelper,
} from "../ipc.ts";
import { LanguageSwitch } from "../LanguageSwitch.tsx";
import { NotifySwitches } from "../NotifySwitches.tsx";
import { m } from "../paraglide/messages.js";
import { Alert, primary, secondary } from "./room-form.tsx";

const route = getRouteApi("/settings");

function errorText(e: LogicSetupError): string {
	switch (e.kind) {
		case "NotArchipelago":
			return m.settings_error_not_archipelago();
		case "NotExecutable":
			return m.settings_error_not_executable();
		case "Changed":
			return m.settings_error_changed();
		case "WriteFailed":
			return m.settings_error_write({ detail: e.detail });
		case "SaveFailed":
			return m.settings_error_save({ detail: e.detail });
	}
}

/** The first thing logic still needs, or that it is ready. */
function statusText(setup: LogicSetup | null): string {
	if (!setup) return m.settings_logic_none();
	if (setup.helper === "Outdated") return m.settings_logic_outdated();
	if (!setup.chosen || setup.helper === "Missing")
		return m.settings_logic_not_set_up();
	return setup.tracker
		? m.settings_logic_ready()
		: m.settings_logic_no_tracker();
}

export function SettingsPage() {
	const router = useRouter();
	const navigate = useNavigate();
	const canGoBack = useCanGoBack();
	return (
		<main className="mx-auto max-w-3xl space-y-4 p-4">
			<div className="flex flex-wrap items-center justify-between gap-2">
				<h2 className="text-xl font-semibold">{m.settings_heading()}</h2>
				<button
					type="button"
					onClick={() =>
						canGoBack ? router.history.back() : navigate({ to: "/" })
					}
					className="text-sm underline"
				>
					{m.setup_back()}
				</button>
			</div>
			<div className="flex flex-wrap items-center justify-end gap-4">
				<NotifySwitches />
				<LanguageSwitch />
			</div>
			<LogicSettings />
		</main>
	);
}

function LogicSettings() {
	const ids = useId();
	const loaded = route.useLoaderData();
	const [setup, setSetup] = useState(loaded);
	const [error, setError] = useState<string | null>(null);
	const [pending, setPending] = useState(false);
	const status = useRef<HTMLParagraphElement>(null);

	/** One at a time. The buttons are never `disabled`, which would drop the keyboard focus. */
	async function run(
		action: () => Promise<Result<LogicSetup | null, LogicSetupError>>,
	): Promise<boolean> {
		if (pending) return false;
		setPending(true);
		setError(null);
		try {
			const res = await action();
			if (!res.ok) setError(errorText(res.error));
			// A failed set-up may have changed something, or found that something had.
			setSetup(res.ok ? res.value : await getLogicSetup());
			return res.ok;
		} catch {
			setError(m.setup_error_unexpected());
			return false;
		} finally {
			setPending(false);
		}
	}

	async function onSetUp(path: string) {
		// The button just used is gone.
		if (await run(() => setUpHelper(path))) status.current?.focus();
	}

	const busy = {
		type: "button" as const,
		"aria-disabled": pending,
		className: `${secondary} aria-disabled:opacity-50`,
	};
	const outdated = setup?.helper === "Outdated";
	const folder = setup && (
		<p>
			{m.settings_worlds_folder()}{" "}
			<code className="wrap-anywhere">{setup.worlds}</code>
		</p>
	);

	return (
		<section aria-labelledby={`${ids}-logic`} className="space-y-3">
			<h3 id={`${ids}-logic`} className="text-lg font-semibold">
				{m.settings_logic_heading()}
			</h3>
			<p className="text-sm text-dim">{m.settings_logic_intro()}</p>
			<p ref={status} role="status" tabIndex={-1} className="font-medium">
				{statusText(setup)}
			</p>
			{setup && (
				<ul className="divide-y divide-raised rounded border border-line text-sm">
					<li aria-label={m.settings_archipelago()} className="space-y-1 p-3">
						<h4 className="text-base font-medium">
							{m.settings_archipelago()}
						</h4>
						<p>
							<code className="wrap-anywhere">{setup.path}</code>
						</p>
						{setup.version && (
							<p className="text-dim">
								{m.settings_archipelago_version({ version: setup.version })}
							</p>
						)}
						{!setup.chosen && (
							<p className="text-dim">{m.settings_archipelago_found()}</p>
						)}
					</li>
					<li aria-label={m.settings_helper()} className="space-y-2 p-3">
						<Title
							text={m.settings_helper()}
							state={outdated ? "outdated" : setup.helper === "Ready"}
						/>
						{!(setup.chosen && setup.helper === "Ready") && (
							<>
								<div id={`${ids}-help`} className="space-y-1 text-dim">
									<p>
										{outdated
											? m.settings_update_help()
											: m.settings_set_up_help()}
									</p>
									{folder}
								</div>
								<button
									{...busy}
									aria-describedby={`${ids}-help`}
									onClick={() => onSetUp(setup.path)}
									className={`${primary} aria-disabled:opacity-50`}
								>
									{outdated ? m.settings_update() : m.settings_set_up()}
								</button>
							</>
						)}
					</li>
					<li aria-label={m.settings_tracker()} className="space-y-2 p-3">
						<Title text={m.settings_tracker()} state={setup.tracker} />
						{!setup.tracker && (
							<div className="space-y-1 text-dim">
								<p>{m.settings_tracker_help()}</p>
								{folder}
							</div>
						)}
					</li>
				</ul>
			)}
			<div className="wrap-anywhere">
				<Alert text={error} />
			</div>
			<div className="flex flex-wrap gap-2">
				<button {...busy} onClick={() => run(chooseArchipelago)}>
					{m.settings_choose()}
				</button>
				<button
					{...busy}
					onClick={() =>
						run(async () => {
							const value = await getLogicSetup();
							// The running room may have been waiting for what was installed.
							await retryLogic();
							return { ok: true, value };
						})
					}
				>
					{m.settings_check_again()}
				</button>
			</div>
		</section>
	);
}

/** A row's heading, and whether its file is installed. */
function Title({ text, state }: { text: string; state: boolean | "outdated" }) {
	return (
		<h4 className="flex flex-wrap items-center gap-2 text-base font-medium">
			{text}
			<span
				className={`rounded bg-raised px-1.5 text-xs ${state === true ? "text-ok" : "text-warn"}`}
			>
				{state === "outdated"
					? m.settings_state_outdated()
					: state
						? m.settings_state_installed()
						: m.settings_state_missing()}
			</span>
		</h4>
	);
}
