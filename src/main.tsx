import {
	createRootRoute,
	createRouter,
	RouterProvider,
} from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { LanguageSwitch } from "./LanguageSwitch.tsx";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";

// Code-based routes: https://tanstack.com/router/latest/docs/framework/react/routing/code-based-routing
const rootRoute = createRootRoute({
	component: () => (
		<header className="flex items-center justify-between p-4">
			<h1 className="text-2xl font-semibold">{m.app_title()}</h1>
			<LanguageSwitch />
		</header>
	),
});

const router = createRouter({ routeTree: rootRoute });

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
