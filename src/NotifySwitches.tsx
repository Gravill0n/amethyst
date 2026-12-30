import { useEffect, useId, useRef, useState } from "react";
import { getNotifyTypes, type NotifyTypes, setNotifyTypes } from "./ipc.ts";
import { m } from "./paraglide/messages.js";

/** Which types of notification are on, for every slot: a panel over the page. */
export function NotifySwitches() {
	const ids = useId();
	const details = useRef<HTMLDetailsElement>(null);
	// What Rust has, as far as we know; `shown` is ahead of it while changes are being saved.
	const saved = useRef<NotifyTypes | null>(null);
	const [shown, setShown] = useState<NotifyTypes | null>(null);
	const [error, setError] = useState<string | null>(null);
	const lastSave = useRef<Promise<void>>(Promise.resolve());

	useEffect(() => {
		const onPointerDown = (e: PointerEvent) => {
			if (details.current && !details.current.contains(e.target as Node))
				details.current.open = false;
		};
		document.addEventListener("pointerdown", onPointerDown);
		return () => document.removeEventListener("pointerdown", onPointerDown);
	}, []);

	/** Loads the saved types; after a failure, the next opening tries again. */
	async function load() {
		if (saved.current) return;
		setError(null);
		try {
			const types = await getNotifyTypes();
			// Closed and reopened meanwhile: the first answer counts, changes may follow it.
			if (saved.current) return;
			saved.current = types;
			setShown(types);
			setError(null);
		} catch (e) {
			if (!saved.current)
				setError(m.notify_types_load_failed({ error: String(e) }));
		}
	}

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

	const types: [keyof NotifyTypes, string][] = [
		["unlocked", m.notify_types_unlocked()],
		["unstuck", m.notify_types_unstuck()],
		["hint", m.notify_types_hint()],
		["goal_achievable", m.notify_types_goal_achievable()],
		["goal_reached", m.notify_types_goal_reached()],
	];

	return (
		<details
			ref={details}
			className="relative text-sm"
			onToggle={(e) => {
				if (e.currentTarget.open) load();
			}}
			onKeyDown={(e) => {
				if (e.key !== "Escape") return;
				e.currentTarget.open = false;
				e.currentTarget.querySelector("summary")?.focus();
			}}
		>
			<summary className="cursor-pointer rounded px-2 py-1 font-medium">
				{m.slot_notify_heading()}
			</summary>
			<div className="absolute right-0 z-10 mt-1 w-80 space-y-2 rounded border border-neutral-300 bg-white p-3 shadow-lg">
				{shown && (
					<fieldset aria-describedby={`${ids}-help`}>
						<legend className="mb-1">{m.notify_types_legend()}</legend>
						{types.map(([type, label]) => (
							<label key={type} className="flex items-center gap-2 py-0.5">
								<input
									type="checkbox"
									checked={shown[type]}
									onChange={(e) => change(type, e.target.checked)}
								/>
								{label}
							</label>
						))}
					</fieldset>
				)}
				{error && (
					<p role="alert" className="break-words text-red-700">
						{error}
					</p>
				)}
				<p id={`${ids}-help`} className="text-neutral-600">
					{m.notify_types_help()}
				</p>
			</div>
		</details>
	);
}
