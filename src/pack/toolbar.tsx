import { RotateCcw, Settings, X } from "lucide-react";
import { type ReactNode, useId, useRef, useState } from "react";
import { m } from "../paraglide/messages.js";

const button =
	"inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-sm font-medium";
const secondary = `${button} border border-neutral-300 hover:bg-neutral-100 disabled:cursor-not-allowed disabled:opacity-50 disabled:hover:bg-transparent`;

/** The Tracker toolbar: the pack's `settings_popup` (when `settings` is given) and "Reset to AP
 * data", which confirms first since it discards every manual change of the slot. Native modal
 * dialogs trap focus, close on Escape and give focus back to their button. */
export function Toolbar({
	settings,
	overrides,
	onReset,
}: {
	settings: ReactNode | null;
	overrides: number;
	onReset: () => Promise<void>;
}) {
	const settingsRef = useRef<HTMLDialogElement>(null);
	const confirmRef = useRef<HTMLDialogElement>(null);
	const statusRef = useRef<HTMLParagraphElement>(null);
	const [failed, setFailed] = useState<string | null>(null);
	// The reset is only queued: it is done once a state without overrides comes in.
	const [asked, setAsked] = useState(false);
	const id = useId();
	const text = failed
		? m.pack_reset_failed({ error: failed })
		: asked && overrides === 0
			? m.pack_reset_done()
			: null;

	async function reset() {
		confirmRef.current?.close();
		// Not back on the reset button, which the reset disables.
		statusRef.current?.focus();
		try {
			await onReset();
			setAsked(true);
		} catch (e) {
			setFailed(String(e));
		}
	}

	return (
		<div className="flex flex-wrap items-center gap-2">
			{settings && (
				<button
					type="button"
					onClick={() => settingsRef.current?.showModal()}
					className={secondary}
				>
					<Settings aria-hidden size={16} />
					{m.pack_settings()}
				</button>
			)}
			<button
				type="button"
				disabled={overrides === 0}
				aria-describedby={`${id}-count`}
				onClick={() => {
					setAsked(false);
					setFailed(null);
					confirmRef.current?.showModal();
				}}
				className={secondary}
			>
				<RotateCcw aria-hidden size={16} />
				{m.pack_reset()}
			</button>
			<span id={`${id}-count`} className="text-sm text-neutral-600">
				{m.pack_overrides({ count: overrides })}
			</span>
			<p
				ref={statusRef}
				tabIndex={-1}
				role={failed ? "alert" : "status"}
				className={`text-sm outline-none ${failed ? "text-red-700" : "text-neutral-600"}`}
			>
				{text}
			</p>

			{settings && (
				<dialog
					ref={settingsRef}
					aria-labelledby={`${id}-settings`}
					className="m-auto max-h-[90vh] max-w-[90vw] overflow-auto bg-black p-2 text-sm text-white backdrop:bg-black/40"
				>
					<div className="mb-2 flex items-center gap-2">
						<h2 id={`${id}-settings`} className="grow font-bold">
							{m.pack_settings()}
						</h2>
						<button
							type="button"
							aria-label={m.pack_settings_close()}
							onClick={() => settingsRef.current?.close()}
							className="rounded p-0.5 hover:bg-white/20 focus-visible:outline-2 focus-visible:outline-sky-400"
						>
							<X aria-hidden size={14} />
						</button>
					</div>
					{settings}
				</dialog>
			)}

			<dialog
				ref={confirmRef}
				aria-labelledby={`${id}-confirm`}
				aria-describedby={`${id}-body`}
				className="m-auto max-w-sm rounded p-4 backdrop:bg-black/40"
			>
				<h2 id={`${id}-confirm`} className="font-semibold">
					{m.pack_reset_title()}
				</h2>
				<p id={`${id}-body`} className="mt-2 text-sm text-neutral-600">
					{m.pack_reset_body({ count: overrides })}
				</p>
				{/* Cancel comes first, so showModal focuses it: an Enter discards nothing. */}
				<div className="mt-4 flex justify-end gap-2">
					<button
						type="button"
						onClick={() => confirmRef.current?.close()}
						className={secondary}
					>
						{m.pack_reset_cancel()}
					</button>
					<button
						type="button"
						onClick={reset}
						className={`${button} bg-red-700 text-white hover:bg-red-600`}
					>
						{m.pack_reset_confirm()}
					</button>
				</div>
			</dialog>
		</div>
	);
}
