import { defineConfig, devices } from "@playwright/test";

// Port 1421: `pnpm dev` keeps 1420 for Tauri's devUrl.
const baseURL = "http://localhost:1421/";

export default defineConfig({
	testDir: "e2e",
	forbidOnly: !!process.env.CI,
	retries: process.env.CI ? 2 : 0,
	use: { baseURL },
	projects: [
		{
			name: "desktop",
			use: {
				...devices["Desktop Chrome"],
				viewport: { width: 1440, height: 900 },
			},
		},
		{
			name: "narrow",
			use: {
				...devices["Desktop Chrome"],
				viewport: { width: 900, height: 700 },
			},
		},
	],
	webServer: {
		command: "pnpm dev:mock --port 1421 --strictPort",
		url: baseURL,
		reuseExistingServer: !process.env.CI,
	},
});
