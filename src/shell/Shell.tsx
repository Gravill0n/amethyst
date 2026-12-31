import { Outlet, useMatch } from "@tanstack/react-router";
import { m } from "../paraglide/messages.js";
import { Sidebar } from "./Sidebar.tsx";

/** Around every page, and never unmounted. The window itself doesn't scroll: the page column does. */
export function Shell() {
	const adding = useMatch({ from: "/rooms/new", shouldThrow: false });
	return (
		<div className="relative flex h-screen">
			<h1 className="sr-only">{m.app_title()}</h1>
			<Sidebar hidden={!!adding} />
			{/* `relative`: else visually hidden text, positioned, would make the window scroll. */}
			<div
				data-scroll-restoration-id="page"
				className="relative min-w-0 flex-1 overflow-y-auto"
			>
				<Outlet />
			</div>
		</div>
	);
}
