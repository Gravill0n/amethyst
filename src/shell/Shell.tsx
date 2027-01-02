import { Outlet, useMatch, useRouter } from "@tanstack/react-router";
import { useEffect, useRef, useState } from "react";
import type { RoomNote } from "../ipc.ts";
import { focusPage } from "../leave.ts";
import { useOverview } from "../live.ts";
import { markRead, usePopUps } from "../notes.ts";
import { m } from "../paraglide/messages.js";
import { ChatPanel } from "../routes/chat-panel.tsx";
import { useShortcut } from "../shortcuts.ts";
import { JumpDialog } from "./JumpDialog.tsx";
import { type Failed, NotesPanel } from "./NotesPanel.tsx";
import { PopUps } from "./PopUps.tsx";
import { RoomClosed } from "./RoomClosed.tsx";
import { openShortcuts, ShortcutsDialog } from "./ShortcutsDialog.tsx";
import { Sidebar } from "./Sidebar.tsx";
import { TopBar } from "./TopBar.tsx";

/** Around every page, and never unmounted. The window itself doesn't scroll: the page column does.
 *
 * On a page change the router puts every element that scrolled back to where that page last had it,
 * and finds it by its `data-scroll-restoration-id`. The chat and the list of games belong to no
 * page: they carry this element's id, and it comes first, so the router finds this one instead,
 * which doesn't scroll. */
export function Shell() {
	const o = useOverview();
	const adding = useMatch({ from: "/rooms/new", shouldThrow: false });
	const open = useMatch({
		from: "/room/$id/slot/$slot",
		shouldThrow: false,
		select: (match) => match.params,
	});
	const router = useRouter();
	const page = useRef<HTMLDivElement>(null);

	// Page Down and the arrows scroll what has the focus, so a new page's column takes it. Before
	// the page shows, so that one of its fields can still take it. An open dialog keeps it: the
	// rest can't be focused.
	useEffect(
		() =>
			router.subscribe("onBeforeLoad", ({ fromLocation, pathChanged }) =>
				focusPage(page.current, !!fromLocation && pathChanged),
			),
		[router],
	);

	/** Which opening of "Go to anything" it is, 0 while closed. */
	const [jumping, setJumping] = useState(0);
	const jump = () => setJumping((n) => n + 1);
	useShortcut("jump", jump);
	const [notes, setNotes] = useState(false);
	const openNotes = () => setNotes(true);
	useShortcut("notes", openNotes);
	const popUps = usePopUps();
	/** Kept while the notification center is closed: it says it once open. */
	const [failed, setFailed] = useState<Failed>();
	const read = (notes: RoomNote[]) => {
		const ids = notes.filter((n) => !n.read).map((n) => n.id);
		if (ids.length)
			markRead(ids).catch((e) => setFailed({ ids, why: String(e) }));
	};
	useShortcut("list", openShortcuts);
	// Not only out of the field: Page Down and the arrows then scroll the page.
	useShortcut("leave", () => page.current?.focus());

	// Not `display: none`, which would lose the scroll positions.
	const side = adding ? "invisible absolute inset-y-0 flex" : "flex shrink-0";
	// Not another player's, nor one of a room that isn't connected.
	const game =
		o?.room_id === open?.id
			? o?.slots.find((s) => s.mine && s.name === open?.slot)
			: undefined;
	return (
		<div
			data-scroll-restoration-id="shell"
			className="relative flex h-screen [&:has(main_h1)>h1]:hidden"
		>
			{/* For a page that couldn't load, which has no title of its own. */}
			<h1 className="sr-only">{m.app_title()}</h1>
			<div className={side}>
				<Sidebar />
			</div>
			<div className="relative flex min-w-0 flex-1 flex-col">
				{/* Hidden, not removed: its keys still work there. */}
				<div hidden={!!adding}>
					<TopBar onJump={jump} onNotes={openNotes} />
				</div>
				{/* `relative`: else visually hidden text, positioned, would make the window scroll. */}
				<div
					ref={page}
					tabIndex={-1}
					data-scroll-restoration-id="page"
					className="@container relative min-h-0 flex-1 overflow-y-auto outline-none"
				>
					<Outlet />
				</div>
				<PopUps
					off={!popUps}
					listed={notes}
					onRead={read}
					onLeave={() => page.current?.focus()}
				/>
			</div>
			{o && (
				<div className={side}>
					{/* Another room starts over: a message half typed for this one isn't for that one. */}
					<ChatPanel key={o.room_id} overview={o} game={game?.name ?? null} />
				</div>
			)}
			{o && <RoomClosed key={o.room_id} overview={o} />}
			<JumpDialog
				opening={jumping}
				onClose={() => setJumping(0)}
				onLeave={() => page.current?.focus()}
			/>
			<NotesPanel
				open={notes}
				// Under the bell, so beside the chat when there is one.
				className={o && !adding ? "mr-88" : "mr-4"}
				failed={failed}
				onRead={read}
				onClose={() => setNotes(false)}
				onLeave={() => page.current?.focus()}
			/>
			<ShortcutsDialog />
		</div>
	);
}
