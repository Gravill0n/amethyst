import { paraglideVitePlugin } from "@inlang/paraglide-js";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Tauri dev server settings: https://v2.tauri.app/start/frontend/vite/
// Tailwind v4 plugin: https://tailwindcss.com/docs/installation/using-vite
// Paraglide v2 Vite plugin: https://inlang.com/m/gerre34r/library-inlang-paraglideJs/vite
export default defineConfig({
	plugins: [
		react(),
		tailwindcss(),
		paraglideVitePlugin({
			project: "./project.inlang",
			outdir: "./src/paraglide",
			// Keep in sync with the `paraglide` script in package.json.
			strategy: ["localStorage", "preferredLanguage", "baseLocale"],
			outputStructure: "message-modules",
		}),
	],
	clearScreen: false,
	server: {
		port: 1420,
		strictPort: true,
		watch: { ignored: ["**/src-tauri/**"] },
	},
});
