import { Outlet, useMatch } from "@tanstack/react-router";
import { useOverview } from "../live.ts";
import { m } from "../paraglide/messages.js";
import { ChatPanel } from "../routes/chat-panel.tsx";
import { Sidebar } from "./Sidebar.tsx";

/** Around every page, and never unmounted. The window itself doesn't scroll: the page column does.
 *
 * On a page change the router puts every element that scrolled back to where that page last had it,
 * and finds it by its `data-scroll-restoration-id`. The chat and the list of games belong to no
 * page: they carry this element's id, and it comes first, so the router finds this one instead,
 * which doesn't scroll. */
export function Shell() {
	const o = useOverview();
	const adding = useMatch({ from: "/rooms/new", shouldThrow: false });
	// Not `display: none`, which would lose the scroll positions.
	const side = adding ? "invisible absolute inset-y-0 flex" : "flex shrink-0";
	return (
		<div data-scroll-restoration-id="shell" className="relative flex h-screen">
			<h1 className="sr-only">{m.app_title()}</h1>
			<div className={side}>
				<Sidebar />
			</div>
			{/* `relative`: else visually hidden text, positioned, would make the window scroll. */}
			<div
				data-scroll-restoration-id="page"
				className="@container relative min-w-0 flex-1 overflow-y-auto"
			>
				<Outlet />
			</div>
			{o && (
				<div className={side}>
					{/* Another room starts over: a message half typed for this one isn't for that one. */}
					<ChatPanel key={o.room_id} overview={o} />
				</div>
			)}
		</div>
	);
}
