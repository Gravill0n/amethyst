import {
	createRootRoute,
	createRouter,
	RouterProvider,
} from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";

// Code-based routes: https://tanstack.com/router/latest/docs/framework/react/routing/code-based-routing
const rootRoute = createRootRoute({
	component: () => (
		<header className="p-4">
			<h1 className="text-2xl font-semibold">Amethyst</h1>
		</header>
	),
});

const router = createRouter({ routeTree: rootRoute });

declare module "@tanstack/react-router" {
	interface Register {
		router: typeof router;
	}
}

const root = document.getElementById("root");
if (!root) throw new Error("#root not found");

createRoot(root).render(
	<StrictMode>
		<RouterProvider router={router} />
	</StrictMode>,
);
