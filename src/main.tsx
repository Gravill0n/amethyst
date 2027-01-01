import {
	createRootRoute,
	createRoute,
	createRouter,
	RouterProvider,
	redirect,
} from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import {
	getLogicSetup,
	getNotifyTypes,
	getRoom,
	listRooms,
	setLocale,
} from "./ipc.ts";
import { followOverview, loadOverview } from "./live.ts";
import { followNotes } from "./notes.ts";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";
import { HintsPage, validateHintsSearch } from "./routes/hints.tsx";
import { RoomOverview, validateRoomSearch } from "./routes/room.tsx";
import { RoomEditScreen } from "./routes/room-edit.tsx";
import { RoomSetup, validateSetupSearch } from "./routes/room-new.tsx";
import { RoomList } from "./routes/rooms.tsx";
import { SettingsPage } from "./routes/settings.tsx";
import { loadSlot, SlotPage } from "./routes/slot.tsx";
import { validateSlotSearch } from "./routes/slot-checks.tsx";
import { Shell } from "./shell/Shell.tsx";

// Code-based routes: https://tanstack.com/router/latest/docs/framework/react/routing/code-based-routing
const rootRoute = createRootRoute({ component: Shell });

// Only a launch at `/` jumps to the active room, so the sidebar's room entry still shows the list.
let launchAtRoot = location.pathname === "/";

const roomsRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/",
	loader: async () => {
		const state = await listRooms();
		const launch = launchAtRoot;
		launchAtRoot = false;
		if (launch && state.active)
			throw redirect({ to: "/room/$id", params: { id: state.active } });
		return state;
	},
	component: RoomList,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.rooms_load_failed()}
		</p>
	),
});

const setupRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/rooms/new",
	validateSearch: validateSetupSearch,
	component: RoomSetup,
});

const roomRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/room/$id",
	validateSearch: validateRoomSearch,
	loader: loadOverview,
	component: RoomOverview,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.overview_load_failed()}
		</p>
	),
});

const editRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/room/$id/edit",
	// Null once the room is deleted: the history can still lead here.
	loader: ({ params }) =>
		getRoom(params.id).catch((e) => {
			if (String(e).startsWith("unknown room")) return null;
			throw e;
		}),
	// Never prefill the form from a cached copy of a room that was edited since.
	gcTime: 0,
	component: RoomEditScreen,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.edit_load_failed()}
		</p>
	),
});

const slotRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/room/$id/slot/$slot",
	validateSearch: validateSlotSearch,
	loader: ({ params }) => loadSlot(params.id, params.slot),
	component: SlotPage,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.overview_load_failed()}
		</p>
	),
});

const hintsRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/room/$id/hints",
	validateSearch: validateHintsSearch,
	loader: loadOverview,
	component: HintsPage,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.overview_load_failed()}
		</p>
	),
});

const settingsRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/settings",
	loader: async () => {
		const [setup, notify] = await Promise.all([
			getLogicSetup(),
			// The rest of the page works without them.
			getNotifyTypes().then(
				(value) => ({ ok: true as const, value }),
				(e) => ({ ok: false as const, error: String(e) }),
			),
		]);
		return { setup, notify };
	},
	// The page keeps its own copy: never start it from a cached one.
	gcTime: 0,
	component: SettingsPage,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.settings_load_failed()}
		</p>
	),
});

const router = createRouter({
	routeTree: rootRoute.addChildren([
		roomsRoute,
		setupRoute,
		roomRoute,
		editRoute,
		slotRoute,
		hintsRoute,
		settingsRoute,
	]),
	// The page column scrolls, not the window: see Shell.
	scrollRestoration: true,
	scrollToTopSelectors: ['[data-scroll-restoration-id="page"]'],
});

declare module "@tanstack/react-router" {
	interface Register {
		router: typeof router;
	}
}

// Client-rendered app: set <html lang> before mounting.
// https://inlang.com/m/gerre34r/library-inlang-paraglideJs/vite
document.documentElement.lang = getLocale();

// Browser-only mock backend; the dynamic import keeps it out of production builds.
if (import.meta.env.VITE_MOCK_IPC === "1") {
	const { installMockIpc } = await import("./mock/ipc.ts");
	installMockIpc();
}

// Not awaited: rendering never depends on it. A language switch reloads the page and sends it again.
setLocale(getLocale()).catch((e) => console.warn("set_locale failed", e));
// Neither: a page that needs the room loads it itself, and shows why it can't.
followOverview().catch((e) => console.warn("overview failed", e));
followNotes().catch((e) => console.warn("notes failed", e));

const root = document.getElementById("root");
if (!root) throw new Error("#root not found");

createRoot(root).render(
	<StrictMode>
		<RouterProvider router={router} />
	</StrictMode>,
);
