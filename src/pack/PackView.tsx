import { useEffect, useRef, useState } from "react";
import {
	getPackState,
	getPackUi,
	onOverview,
	type PackState,
	type PackUi,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";

/** Slot `name`'s tracker: its pack UI, and its state pulled on every overview event. The UI is
 * fetched again only when `PackState.ui_rev` changes. */
export function PackView({ name }: { name: string }) {
	const [ui, setUi] = useState<PackUi | null>(null);
	const [state, setState] = useState<PackState | null>(null);
	const [error, setError] = useState<string | null>(null);
	// Refs, not state: StrictMode's second effect run and overlapping polls must see them at once.
	const rev = useRef<number | null>(null);
	const uiRev = useRef<number | null>(null);

	useEffect(() => {
		let live = true;
		const fail = (e: unknown) => live && setError(String(e));
		async function pull() {
			const st = await getPackState(name, rev.current);
			if (!live || !st) return;
			rev.current = st.rev;
			setState(st);
			if (st.ui_rev === uiRev.current) return;
			uiRev.current = st.ui_rev;
			const next = await getPackUi(name);
			if (!live) return;
			// Not evaluated yet after all: ask again on the next state.
			if (!next) uiRev.current = null;
			setUi(next);
		}
		pull().catch(fail);
		const unlisten = onOverview(() => {
			pull().catch(fail);
		});
		return () => {
			live = false;
			unlisten.then((f) => f());
		};
	}, [name]);

	if (error)
		return (
			<p role="alert" className="text-sm text-red-700">
				{m.pack_failed({ error })}
			</p>
		);
	if (!ui || !state)
		return (
			<p role="status" className="text-sm text-neutral-500">
				{m.pack_loading()}
			</p>
		);
	if (!ui.root)
		return <p className="text-sm text-neutral-500">{m.pack_no_layout()}</p>;
	// Task 16 renders `ui.layouts[ui.root]` here.
	return <div data-layout={ui.root} />;
}
