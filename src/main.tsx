import {
	createRootRoute,
	createRoute,
	createRouter,
	Link,
	Outlet,
	RouterProvider,
} from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { listRooms } from "./ipc.ts";
import { LanguageSwitch } from "./LanguageSwitch.tsx";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";
import { RoomList } from "./routes/rooms.tsx";

// Code-based routes: https://tanstack.com/router/latest/docs/framework/react/routing/code-based-routing
const rootRoute = createRootRoute({
	component: () => (
		<>
			<header className="flex items-center justify-between p-4">
				<h1 className="text-2xl font-semibold">{m.app_title()}</h1>
				<LanguageSwitch />
			</header>
			<Outlet />
		</>
	),
});

const roomsRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/",
	loader: listRooms,
	component: RoomList,
	errorComponent: () => (
		<p role="alert" className="p-4">
			{m.rooms_load_failed()}
		</p>
	),
});

// Placeholders: Task 13 fills the setup route, Task 14 the room overview.
function Placeholder({ text }: { text: string }) {
	return (
		<main className="mx-auto max-w-3xl p-4">
			<p>{text}</p>
			<Link to="/" className="text-sm underline">
				{m.rooms_back()}
			</Link>
		</main>
	);
}

const setupRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/rooms/new",
	component: () => <Placeholder text={m.setup_placeholder()} />,
});

const roomRoute = createRoute({
	getParentRoute: () => rootRoute,
	path: "/room/$id",
	component: () => <Placeholder text={m.room_placeholder()} />,
});

const router = createRouter({
	routeTree: rootRoute.addChildren([roomsRoute, setupRoute, roomRoute]),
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

const root = document.getElementById("root");
if (!root) throw new Error("#root not found");

createRoot(root).render(
	<StrictMode>
		<RouterProvider router={router} />
	</StrictMode>,
);
