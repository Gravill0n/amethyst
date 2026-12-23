import { TriangleAlert, X } from "lucide-react";
import { type RefObject, useEffect, useRef, useState } from "react";
import {
	clickItem,
	clickSection,
	getOverview,
	getPackState,
	getPackUi,
	type ItemButton,
	onOverview,
	type PackState,
	type PackUi,
	packImageUrl,
	resetOverrides,
} from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { Layout, type LayoutCtx } from "./layout.tsx";
import { MapStore } from "./mapview.ts";
import { Toolbar } from "./toolbar.tsx";

/** One pull of slot `name`: its state, and when its `ui_rev` changed the UI first, so both land
 * in the same render. Revs grow process-wide, so a reply no newer than the last is dropped:
 * overlapping pulls (a click's and an overview event's) can resolve out of order. */
export async function pullPack(
	name: string,
	refs: { rev: RefObject<number | null>; uiRev: RefObject<number | null> },
	live: () => boolean,
	set: { state: (st: PackState) => void; ui: (ui: PackUi | null) => void },
) {
	const { rev, uiRev } = refs;
	const st = await getPackState(name, rev.current);
	if (!live() || !st || (rev.current !== null && st.rev <= rev.current)) return;
	rev.current = st.rev;
	if (st.ui_rev !== uiRev.current) {
		uiRev.current = st.ui_rev;
		const next = await getPackUi(name);
		// A later pull fetches a newer UI and shows its own state with it.
		if (!live() || uiRev.current !== st.ui_rev) return;
		// Not evaluated yet after all: ask again on the next state.
		if (!next) uiRev.current = null;
		set.ui(next);
		// A newer state came in meanwhile and is already shown.
		if (rev.current !== st.rev) return;
	}
	set.state(st);
}

/** Slot `name`'s tracker: its pack UI, and its state pulled on every overview event and after
 * each click. The UI is fetched again only when `PackState.ui_rev` changes. Images come from the
 * overview's current runner. */
export function PackView({ name }: { name: string }) {
	const [ui, setUi] = useState<PackUi | null>(null);
	const [state, setState] = useState<PackState | null>(null);
	const [error, setError] = useState<string | null>(null);
	// A failed click keeps the tracker: it is shown above it until dismissed.
	const [clickError, setClickError] = useState<string | null>(null);
	const [runner, setRunner] = useState<number | null>(null);
	const pullRef = useRef<() => Promise<void>>(async () => {});
	// Refs, not state: StrictMode's second effect run and overlapping polls must see them at once.
	const rev = useRef<number | null>(null);
	const uiRev = useRef<number | null>(null);
	const tabs = useRef(new Map<string, number>());
	const maps = useRef(new MapStore());
	const hinted = useRef(new Map<string, number>());

	useEffect(() => {
		let live = true;
		const fail = (e: unknown) => live && setError(String(e));
		const pull = () =>
			pullPack(name, { rev, uiRev }, () => live, {
				state: setState,
				ui: setUi,
			});
		pullRef.current = pull;
		pull().catch(fail);
		getOverview().then((o) => live && o && setRunner(o.runner), fail);
		const unlisten = onOverview((o) => {
			setRunner(o.runner);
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
	if (!ui || !state || runner === null)
		return (
			<p role="status" className="text-sm text-neutral-500">
				{m.pack_loading()}
			</p>
		);
	if (!ui.root)
		return <p className="text-sm text-neutral-500">{m.pack_no_layout()}</p>;
	const ctx: LayoutCtx = {
		ui,
		state,
		tabs: tabs.current,
		maps: maps.current,
		hinted: hinted.current,
		img: (path) => packImageUrl(runner, name, path),
		click: (code: string, button: ItemButton) => {
			clickItem(name, code, button)
				.then(() => pullRef.current())
				.catch((e) => setClickError(String(e)));
		},
		section: (location, index, button) => {
			clickSection(name, location, index, button)
				.then(() => pullRef.current())
				.catch((e) => setClickError(String(e)));
		},
	};
	// PopTracker's window is black with white text; pack backgrounds paint over it.
	return (
		<div className="space-y-2">
			<Toolbar
				settings={ui.settings && <Layout ctx={ctx} root={ui.settings} />}
				overrides={state.overrides}
				onReset={() => resetOverrides(name).then(() => pullRef.current())}
			/>
			{clickError && (
				<p
					role="alert"
					className="flex items-center gap-2 rounded border border-red-300 bg-red-50 p-2 text-sm text-red-800"
				>
					<TriangleAlert aria-hidden size={16} />
					<span className="grow">
						{m.pack_click_failed({ error: clickError })}
					</span>
					<button
						type="button"
						onClick={() => setClickError(null)}
						aria-label={m.pack_click_dismiss()}
						className="rounded p-1 hover:bg-red-100"
					>
						<X aria-hidden size={16} />
					</button>
				</p>
			)}
			<div
				data-layout={ui.root}
				className="flex h-[75vh] min-h-96 flex-col overflow-auto bg-black text-sm text-white"
			>
				<Layout ctx={ctx} root={ui.root} />
			</div>
		</div>
	);
}
