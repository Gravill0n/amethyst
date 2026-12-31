import { createRef } from "react";
import { m } from "../paraglide/messages.js";
import { SHORTCUTS, type ShortcutId } from "../shortcuts.ts";
import { Kbd } from "../ui.tsx";

const dialog = createRef<HTMLDialogElement>();

/** Shows the list of shortcuts, from any page. Closing it gives the focus back. */
export const openShortcuts = () => dialog.current?.showModal();

const GROUPS = [
	["move", m.shortcuts_move],
	["any", m.shortcuts_any],
	["game", m.shortcuts_game],
] as const;

/** The list of shortcuts. Rendered once, by the shell. */
export function ShortcutsDialog() {
	const ids = Object.keys(SHORTCUTS) as ShortcutId[];
	return (
		<dialog
			ref={dialog}
			aria-labelledby="shortcuts-title"
			className="mx-auto mt-23 mb-4 max-h-[calc(100%-7rem)] w-190 rounded-xl border border-line bg-panel px-6 pt-5 pb-6 leading-5.5 text-ink backdrop:bg-deep/75"
		>
			<div className="mb-3.5 flex items-center justify-between">
				<h2 id="shortcuts-title" className="text-xl">
					{m.shortcuts_heading()}
				</h2>
				<button
					type="button"
					aria-label={`${m.shortcuts_close()} (${m.shortcuts_leave_keys()})`}
					onClick={() => dialog.current?.close()}
					className="-m-2 flex rounded-lg p-2 hover:bg-raised"
				>
					<Kbd id="leave" inList />
				</button>
			</div>
			<div className="columns-2 gap-10">
				{GROUPS.map(([group, heading]) => (
					<section key={group} className="mb-3.5 break-inside-avoid last:mb-0">
						<h3 className="mb-1.5 font-sans text-sm font-normal text-dim">
							{heading()}
						</h3>
						<ul>
							{ids.map((id) => {
								const s = SHORTCUTS[id];
								return (
									s?.group === group &&
									s.label && (
										<li
											key={id}
											className="flex min-h-9.5 items-center justify-between gap-3"
										>
											{s.label()} <Kbd id={id} inList />
										</li>
									)
								);
							})}
						</ul>
					</section>
				))}
			</div>
		</dialog>
	);
}
