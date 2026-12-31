import { useEffect, useId, useRef, useState } from "react";
import { type NotifyTypes, type Result, setNotifyTypes } from "./ipc.ts";
import { m } from "./paraglide/messages.js";
import { Alert } from "./routes/room-form.tsx";

/** Which types of notification are on, for all your games: a section of Settings. `loaded` is what
 * Rust had when the page opened, or why it can't be read. */
export function NotifySwitches({
	loaded,
}: {
	loaded: Result<NotifyTypes, string>;
}) {
	const ids = useId();
	const types = loaded.ok ? loaded.value : null;
	// What Rust has, as far as we know; `shown` is ahead of it while changes are being saved.
	const saved = useRef(types);
	const [shown, setShown] = useState(types);
	const [error, setError] = useState(
		loaded.ok ? null : m.notify_types_load_failed({ error: loaded.error }),
	);
	const lastSave = useRef<Promise<void>>(Promise.resolve());
	const alert = useRef<HTMLDivElement>(null);

	// It can be just below what a small window shows.
	useEffect(() => {
		if (error && saved.current)
			alert.current?.scrollIntoView({ block: "nearest" });
	}, [error]);

	/** Saves one change after the ones before it, on top of those that worked: Rust takes the full
	 * set, so building it any earlier could save again a change that failed. */
	function change(type: keyof NotifyTypes, on: boolean) {
		setShown((s) => s && { ...s, [type]: on });
		setError(null);
		const save = lastSave.current.then(async () => {
			if (!saved.current) return;
			const types = { ...saved.current, [type]: on };
			try {
				await setNotifyTypes(types);
				saved.current = types;
			} catch (e) {
				setError(m.notify_types_save_failed({ error: String(e) }));
			}
			// Not before the last one: a box clicked again meanwhile would flicker back.
			if (lastSave.current === save) setShown(saved.current);
		});
		lastSave.current = save;
	}

	const labels: [keyof NotifyTypes, string][] = [
		["unlocked", m.notify_types_unlocked()],
		["unstuck", m.notify_types_unstuck()],
		["hint", m.notify_types_hint()],
		["goal_achievable", m.notify_types_goal_achievable()],
		["goal_reached", m.notify_types_goal_reached()],
	];

	return (
		<section aria-labelledby={`${ids}-title`}>
			<h2 id={`${ids}-title`} className="text-lg leading-6.5">
				{m.settings_notify_heading()}
			</h2>
			{shown && (
				<fieldset
					aria-describedby={`${ids}-help`}
					className="border-b border-raised py-2"
				>
					<legend className="text-sm text-dim">
						{m.notify_types_legend()}
					</legend>
					<div className="grid grid-cols-[repeat(auto-fit,minmax(min(230px,100%),1fr))] gap-x-5">
						{labels.map(([type, label]) => (
							<label key={type} className="flex min-h-10 items-center gap-2.5">
								<input
									type="checkbox"
									checked={shown[type]}
									onChange={(e) => change(type, e.target.checked)}
									className="size-4.5 shrink-0"
								/>
								{label}
							</label>
						))}
					</div>
					<p id={`${ids}-help`} className="text-sm text-dim">
						{m.notify_types_help()}
					</p>
				</fieldset>
			)}
			<div ref={alert} className="mt-3 scroll-my-4 wrap-anywhere empty:hidden">
				<Alert text={error} />
			</div>
		</section>
	);
}
