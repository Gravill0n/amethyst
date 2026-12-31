import { Link } from "@tanstack/react-router";
import { Flag, TriangleAlert } from "lucide-react";
import { type RefObject, useEffect, useRef, useState } from "react";
import {
	chooseSlotYaml,
	type LogicWhy,
	retryLogic,
	type SlotDetail,
	type SlotLogic,
} from "../ipc.ts";
import { WHY_TEXT } from "../overview.ts";
import { m } from "../paraglide/messages.js";
import { Alert, primary, secondary } from "./room-form.tsx";

/** After `WHY_TEXT`: more about the reason, and what to do. */
export const HELP_TEXT: Record<LogicWhy, () => string> = {
	no_archipelago: m.slot_help_no_archipelago,
	not_set_up: m.slot_help_not_set_up,
	no_tracker: m.slot_help_no_tracker,
	no_start: m.slot_help_no_start,
	timeout: m.slot_help_timeout,
	stopped: m.slot_help_stopped,
	no_apworld: m.slot_help_no_apworld,
	needs_yaml: m.slot_help_needs_yaml,
	bad_yaml: m.slot_help_bad_yaml,
	disabled: m.slot_help_disabled,
	generator: m.slot_help_generator,
	crash: m.slot_help_crash,
};
/** Instead of it for a detail that is a code, by `why:detail`. */
const CODE_TEXT: Record<string, (() => string) | undefined> = {
	"needs_yaml:several": m.slot_help_needs_yaml_several,
	"bad_yaml:wrong_name": m.slot_help_bad_yaml_wrong_name,
	"bad_yaml:wrong_game": m.slot_help_bad_yaml_wrong_game,
	"bad_yaml:unreadable": m.slot_help_bad_yaml_unreadable,
	"bad_yaml:too_large": m.slot_help_bad_yaml_too_large,
	"bad_yaml:several": m.slot_help_bad_yaml_several,
	"bad_yaml:not_saved": m.slot_help_bad_yaml_not_saved,
};
/** The set-up is missing something, which is the same for every slot. */
export const IN_SETTINGS: LogicWhy[] = [
	"no_archipelago",
	"not_set_up",
	"no_tracker",
	"no_start",
];
const RETRIABLE: LogicWhy[] = [
	"no_start",
	"timeout",
	"stopped",
	"no_apworld",
	"needs_yaml",
	"generator",
	"crash",
];

/** The button that chooses the slot's YAML; null where another one would change nothing. */
export function yamlButton({
	logic,
	uses_yaml,
}: Pick<SlotDetail, "logic" | "uses_yaml">): string | null {
	const why = logic.kind === "Unavailable" ? logic.detail.why : null;
	if (why === "needs_yaml" || why === "bad_yaml") return m.slot_yaml_choose();
	const loads =
		logic.kind === "Ready" ||
		why === "generator" ||
		why === "timeout" ||
		why === "crash";
	return uses_yaml && loads ? m.slot_yaml_choose_another() : null;
}

/** The text for a detail that is a code. */
export const codeText = (none: { why: LogicWhy; detail: string | null }) =>
	CODE_TEXT[`${none.why}:${none.detail}`]?.();

/** Choosing the YAML of slot `name`, while there is a button for it (`offered`). `home` takes the
 * focus that the button loses when it goes. */
export function useYaml(
	name: string,
	offered: boolean,
	home: RefObject<HTMLElement | null>,
	onTaken?: () => void,
) {
	const [error, setError] = useState<string | null>(null);
	/** From the click on the YAML button until the file is taken, refused or not chosen. */
	const [choosing, setChoosing] = useState(false);
	const [chosen, setChosen] = useState(false);

	useEffect(() => {
		if (chosen && !offered && document.activeElement === document.body)
			home.current?.focus();
	}, [chosen, offered, home]);

	function reset(error: string | null) {
		setChosen(false);
		setError(error);
	}

	async function choose() {
		if (choosing) return;
		setChoosing(true);
		reset(null);
		try {
			const res = await chooseSlotYaml(name);
			if (res.ok) {
				setChosen(res.value);
				if (res.value) onTaken?.();
			} else if (res.error.kind === "Refused") {
				const why = CODE_TEXT[`bad_yaml:${res.error.detail}`];
				const reason = (why ?? m.slot_help_bad_yaml)();
				setError(m.slot_yaml_refused({ reason }));
			} else setError(m.setup_error_unexpected());
		} catch {
			setError(m.setup_error_unexpected());
		} finally {
			setChoosing(false);
		}
	}
	return { error, choosing, chosen, choose, reset };
}

/** Whether the goal is in logic, or why nothing is and what to do about it. */
export function Logic({
	slot,
	unknown,
	hold,
}: {
	slot: SlotDetail;
	/** The game never connected: its logic doesn't load yet. */
	unknown: boolean;
	/** `true`: the slot's data stays as it is, until `false` reads it again. */
	hold: (on: boolean) => void;
}) {
	const section = useRef<HTMLElement>(null);
	// The logic you retried: loading, until newer data replaces it.
	const [retried, setRetried] = useState<SlotLogic | null>(null);
	const logic: SlotLogic =
		slot.logic === retried ? { kind: "Loading" } : slot.logic;
	const none = logic.kind === "Unavailable" ? logic.detail : null;
	const code = none && codeText(none);
	const yaml = yamlButton({ ...slot, logic });

	const { error, choosing, chosen, choose, reset } = useYaml(
		slot.name,
		!!yaml,
		section,
		() => hold(false),
	);

	async function retry() {
		if (choosing) return;
		// The button is about to go. Not to the status, which would be read twice.
		section.current?.focus();
		setRetried(slot.logic);
		// The old reason, read once more, would look like the retry's result.
		hold(true);
		reset(null);
		try {
			await retryLogic();
		} catch {
			setRetried(null);
			reset(m.setup_error_unexpected());
		} finally {
			hold(false);
		}
	}

	// Never `disabled`, which would drop the focus.
	const busy = { type: "button" as const, "aria-disabled": choosing };
	const goal =
		logic.kind !== "Ready"
			? null
			: slot.goal_status === 30
				? { text: m.slot_goal_done(), tone: "text-accent" }
				: logic.detail.goal
					? { text: m.slot_goal_in_logic(), tone: "text-ok" }
					: { text: m.slot_goal_out_of_logic(), tone: "text-dim" };
	const options = logic.kind === "Ready" && slot.options_from_yaml;
	// With no more than its status it goes on the legend's line, else under it.
	const wide = none || options || yaml || chosen || error;

	return (
		<section
			ref={section}
			tabIndex={-1}
			aria-label={m.settings_logic_heading()}
			className={`flex flex-wrap items-center gap-x-4 gap-y-3 rounded-[10px] ${wide ? "basis-full" : ""} ${none ? "border border-warn bg-panel px-4 py-3.5" : ""}`}
		>
			{none && (
				<TriangleAlert aria-hidden size={22} className="shrink-0 text-warn" />
			)}
			<div className={`min-w-0 space-y-2 ${wide ? "flex-1 basis-70" : ""}`}>
				<div role="status" aria-label={m.settings_logic_heading()}>
					{logic.kind === "Loading" && !unknown && (
						<p className="text-dim">{m.slot_logic_loading()}</p>
					)}
					{goal && (
						<p className={`flex items-center gap-2 ${goal.tone}`}>
							<Flag aria-hidden size={16} className="shrink-0" />
							{goal.text}
						</p>
					)}
					{none && (
						<>
							<p>
								<span className="mr-1 rounded bg-raised px-1.5 py-0.5 text-xs">
									{m.overview_logic_none()}
								</span>{" "}
								<strong>{WHY_TEXT[none.why]()}</strong>
							</p>
							<p className="text-dim">{code ?? HELP_TEXT[none.why]()}</p>
						</>
					)}
					{chosen && logic.kind !== "Loading" && (
						<p className="mt-1">{m.slot_yaml_chosen()}</p>
					)}
				</div>
				{options && (
					<p className="max-w-prose text-sm text-dim">
						{m.slot_logic_options()}
					</p>
				)}
				{none?.detail && !code && (
					<details className="text-sm">
						<summary className="cursor-pointer">
							{m.slot_logic_detail()}
						</summary>
						{/* From outside (a Python error…), cut at 1000 characters by Rust. */}
						<pre className="mt-1 rounded bg-deep p-2 text-xs whitespace-pre-wrap wrap-anywhere">
							{none.detail}
						</pre>
					</details>
				)}
				{logic.kind !== "Loading" && <Alert text={error} />}
			</div>
			{/* One row for all, so that the YAML button keeps the focus when the logic changes. */}
			<div className="flex flex-wrap gap-2 empty:hidden">
				{yaml && (
					<button
						{...busy}
						onClick={choose}
						className={`${none?.why === "needs_yaml" || none?.why === "bad_yaml" ? primary : secondary} aria-disabled:opacity-50`}
					>
						{yaml}
					</button>
				)}
				{none && IN_SETTINGS.includes(none.why) && (
					<Link to="/settings" className={secondary}>
						{m.slot_logic_settings()}
					</Link>
				)}
				{none && RETRIABLE.includes(none.why) && (
					<button
						{...busy}
						onClick={retry}
						className={`${secondary} aria-disabled:opacity-50`}
					>
						{m.slot_logic_retry()}
					</button>
				)}
			</div>
		</section>
	);
}
