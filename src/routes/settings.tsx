import { getRouteApi } from "@tanstack/react-router";
import { Check, TriangleAlert } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import {
	chooseArchipelago,
	getLogicSetup,
	type LogicSetup,
	type LogicSetupError,
	type Result,
	retryLogic,
	setUpHelper,
} from "../ipc.ts";
import {
	NotifySwitches,
	RowCheckbox,
	SystemSwitch,
} from "../NotifySwitches.tsx";
import { switchPopUps, usePopUps } from "../notes.ts";
import { m } from "../paraglide/messages.js";
import { getLocale, locales, setLocale } from "../paraglide/runtime.js";
import { openShortcuts } from "../shell/ShortcutsDialog.tsx";
import { PageHeader } from "../ui.tsx";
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

const needsSetUp = (setup: LogicSetup | null) =>
	!!setup && !(setup.chosen && setup.helper === "Ready");

export function SettingsPage() {
	return (
		<main className="max-w-5xl space-y-4.5 p-4 leading-5.5">
			<PageHeader title={m.settings_heading()} />
			<div className="max-w-205 space-y-6">
				<LogicSettings />
				<NotifySwitches loaded={route.useLoaderData().notify}>
					<WhereSettings />
				</NotifySwitches>
				<GeneralSettings />
			</div>
		</main>
	);
}

function LogicSettings() {
	const ids = useId();
	const loaded = route.useLoaderData().setup;
	const [setup, setSetup] = useState(loaded);
	const [error, setError] = useState<string | null>(null);
	const [pending, setPending] = useState(false);
	const status = useRef<HTMLParagraphElement>(null);
	const alert = useRef<HTMLDivElement>(null);

	// In a small window the button that failed can be far below it.
	useEffect(() => {
		if (error) alert.current?.scrollIntoView({ block: "nearest" });
	}, [error]);

	/** One at a time; gives what is then shown. The buttons are never `disabled`, which would drop the
	 * keyboard focus. */
	async function run(
		action: () => Promise<Result<LogicSetup | null, LogicSetupError>>,
	): Promise<LogicSetup | null> {
		if (pending) return setup;
		setPending(true);
		setError(null);
		try {
			const res = await action();
			if (!res.ok) setError(errorText(res.error));
			// A failed set-up may have changed something, or found that something had.
			const now = res.ok ? res.value : await getLogicSetup();
			setSetup(now);
			return now;
		} catch {
			setError(m.setup_error_unexpected());
			return setup;
		} finally {
			setPending(false);
		}
	}

	async function onSetUp(path: string) {
		// The button just used is gone.
		if (!needsSetUp(await run(() => setUpHelper(path))))
			status.current?.focus();
	}

	const busy = { type: "button" as const, "aria-disabled": pending };
	const outdated = setup?.helper === "Outdated";
	const folder = setup && (
		<p>
			{m.settings_worlds_folder()} <Path>{setup.worlds}</Path>
		</p>
	);

	return (
		<section aria-labelledby={`${ids}-logic`} className="space-y-3">
			<div>
				<h2 id={`${ids}-logic`} className="text-lg leading-6.5">
					{m.settings_logic_heading()}
				</h2>
				<p className="text-sm text-dim">{m.settings_logic_intro()}</p>
			</div>
			<div className="flex flex-wrap items-center justify-between gap-x-5 gap-y-2">
				<p
					ref={status}
					role="status"
					tabIndex={-1}
					className="min-w-0 flex-1 basis-60 font-semibold"
				>
					{statusText(setup)}
				</p>
				<button
					{...busy}
					className={`${secondary} aria-disabled:opacity-50`}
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
			<div ref={alert} className="scroll-my-4 wrap-anywhere">
				<Alert text={error} />
			</div>
			<ul className="border-t border-raised">
				<Row
					title={m.settings_archipelago()}
					state={
						!setup ? (
							<State tone="warn">{m.settings_state_not_found()}</State>
						) : (
							setup.version && (
								<State tone={setup.chosen ? "ok" : "dim"}>
									{m.settings_archipelago_version({ version: setup.version })}
								</State>
							)
						)
					}
					action={
						// Always here, so that it keeps the focus.
						<button
							{...busy}
							className={`${secondary} aria-disabled:opacity-50`}
							aria-label={
								setup?.chosen ? m.settings_change_archipelago() : undefined
							}
							onClick={() => run(chooseArchipelago)}
						>
							{setup?.chosen ? m.settings_change() : m.settings_choose()}
						</button>
					}
				>
					{setup && <Path>{setup.path}</Path>}
					{setup && !setup.chosen && <p>{m.settings_archipelago_found()}</p>}
				</Row>
				{setup && (
					<>
						<Row
							title={m.settings_helper()}
							state={
								outdated ? (
									<State tone="warn">{m.settings_state_outdated()}</State>
								) : (
									<Installed yes={setup.helper === "Ready"} />
								)
							}
							action={
								needsSetUp(setup) && (
									<button
										{...busy}
										className={`${primary} aria-disabled:opacity-50`}
										aria-describedby={`${ids}-help`}
										onClick={() => onSetUp(setup.path)}
									>
										{outdated ? m.settings_update() : m.settings_set_up()}
									</button>
								)
							}
						>
							{needsSetUp(setup) && (
								<div id={`${ids}-help`} className="space-y-1">
									<p>
										{outdated
											? m.settings_update_help()
											: m.settings_set_up_help()}
									</p>
									{folder}
								</div>
							)}
						</Row>
						<Row
							title={m.settings_tracker()}
							state={<Installed yes={setup.tracker} />}
						>
							{!setup.tracker && (
								<>
									<p>{m.settings_tracker_help()}</p>
									{folder}
								</>
							)}
						</Row>
						<FolderRow
							title={m.settings_apworlds()}
							path={setup.worlds}
							files={setup.apworlds}
						/>
						<FolderRow
							title={m.settings_yamls()}
							path={setup.players}
							files={setup.yamls}
						>
							<p>{m.settings_yamls_help()}</p>
						</FolderRow>
					</>
				)}
			</ul>
		</section>
	);
}

/** Where notifications show, besides the notification center. */
function WhereSettings() {
	const ids = useId();
	return (
		<ul>
			<Row
				beside
				title={m.settings_popups()}
				action={
					<RowCheckbox
						aria-label={m.settings_popups()}
						aria-describedby={`${ids}-popups`}
						checked={usePopUps()}
						onChange={(e) => switchPopUps(e.target.checked)}
					/>
				}
			>
				<p id={`${ids}-popups`}>{m.settings_popups_help()}</p>
			</Row>
			<Row
				beside
				title={m.settings_system()}
				action={
					<SystemSwitch
						aria-label={m.settings_system()}
						aria-describedby={`${ids}-system`}
					/>
				}
			>
				<p id={`${ids}-system`}>{m.settings_system_help()}</p>
			</Row>
		</ul>
	);
}

const LANGUAGES = { en: "English", fr: "Français" };
/** Set while the page reloads in another language: the select then takes the focus back. */
const CHANGED = "language-changed";

function GeneralSettings() {
	const ids = useId();
	const language = useRef<HTMLSelectElement>(null);
	useEffect(() => {
		if (!sessionStorage.getItem(CHANGED)) return;
		sessionStorage.removeItem(CHANGED);
		language.current?.focus({ preventScroll: true });
	}, []);

	return (
		<section aria-labelledby={`${ids}-title`}>
			<h2 id={`${ids}-title`} className="text-lg leading-6.5">
				{m.settings_general_heading()}
			</h2>
			<ul>
				<Row
					title={m.language_label()}
					action={
						<select
							ref={language}
							aria-label={m.language_label()}
							aria-describedby={`${ids}-language`}
							value={getLocale()}
							onChange={(e) => {
								sessionStorage.setItem(CHANGED, "1");
								// Saves the choice and reloads the page, which tells Rust (main.tsx).
								setLocale(e.target.value as keyof typeof LANGUAGES);
							}}
							className="h-11 min-w-37.5 rounded-lg border border-line px-3"
						>
							{locales.map((l) => (
								<option key={l} value={l} lang={l}>
									{LANGUAGES[l]}
								</option>
							))}
						</select>
					}
				>
					<p id={`${ids}-language`}>{m.settings_language_help()}</p>
				</Row>
				<Row
					title={m.shortcuts_heading()}
					action={
						<button
							type="button"
							aria-haspopup="dialog"
							onClick={openShortcuts}
							className={secondary}
						>
							{m.settings_shortcuts_show()}
						</button>
					}
				>
					<p>{m.settings_shortcuts_help()}</p>
				</Row>
			</ul>
		</section>
	);
}

/** A setting: what it is, its state and its button, which go under the text in a tight column unless
 * `beside`. */
function Row(props: {
	title: string;
	state?: ReactNode;
	action?: ReactNode;
	beside?: boolean;
	children?: ReactNode;
}) {
	return (
		<li
			aria-label={props.title}
			className="flex flex-wrap items-center gap-x-5 gap-y-2 border-b border-raised py-2.75"
		>
			<div
				className={`min-w-0 flex-1 basis-75 ${props.beside ? "" : "tight:basis-full"}`}
			>
				<h3 className="font-sans">{props.title}</h3>
				<div className="space-y-1 text-sm leading-4.75 text-dim">
					{props.children}
				</div>
			</div>
			{props.state}
			{props.action}
		</li>
	);
}

/** A folder that Archipelago chose, and how many of its files count. */
function FolderRow(props: {
	title: string;
	path: string;
	files: number | null;
	children?: ReactNode;
}) {
	return (
		<Row
			title={props.title}
			state={
				props.files ? (
					<State tone="ok">
						{m.settings_files_found({ count: props.files })}
					</State>
				) : (
					<State tone="dim">{m.settings_files_none()}</State>
				)
			}
		>
			{props.children}
			<Path>{props.path}</Path>
			{props.files === null && <p>{m.settings_folder_unreadable()}</p>}
		</Row>
	);
}

const Path = (props: { children: string }) => (
	<code className="font-sans wrap-anywhere">{props.children}</code>
);

const TONE = { ok: "text-ok", warn: "text-warn", dim: "text-dim" };

function State(props: { tone: keyof typeof TONE; children: string }) {
	const Icon = { ok: Check, warn: TriangleAlert, dim: null }[props.tone];
	return (
		<span className={`flex items-center gap-1.5 ${TONE[props.tone]}`}>
			{Icon && <Icon aria-hidden size={16} className="shrink-0" />}
			{props.children}
		</span>
	);
}

const Installed = ({ yes }: { yes: boolean }) => (
	<State tone={yes ? "ok" : "warn"}>
		{yes ? m.settings_state_installed() : m.settings_state_missing()}
	</State>
);
