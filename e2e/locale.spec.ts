import { expect, type Page, test } from "@playwright/test";

/** The locales this page load sent to Rust (the mock's call log starts empty on every load). */
const sentLocales = (page: Page) =>
	page.evaluate(() =>
		(
			window as unknown as {
				__mockIpcCalls: { cmd: string; args: { locale: string } }[];
			}
		).__mockIpcCalls
			.filter((c) => c.cmd === "set_locale")
			.map((c) => c.args.locale),
	);

test("choosing a language changes the app and its notifications, in place, and survives a restart", async ({
	page,
}) => {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));

	// A fixed browser language, so preferredLanguage can't pick French first.
	await page.addInitScript(() => {
		Object.defineProperty(navigator, "languages", { get: () => ["en-US"] });
	});

	await page.goto("/settings?mockRooms=1&mockActive=1");
	const english = page.getByRole("combobox", { name: "Language" });
	await expect(english).toHaveValue("en");
	await expect(english).toHaveAccessibleDescription(
		"Changes the app and its notifications.",
	);
	await expect(page.locator("html")).toHaveAttribute("lang", "en");
	expect(await sentLocales(page)).toEqual(["en"]);
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	await english.focus();
	const top = (await english.boundingBox())?.y ?? 0;

	await english.selectOption("Français");

	const french = page.getByRole("combobox", { name: "Langue" });
	await expect(french).toHaveValue("fr");
	await expect(french).toBeFocused();
	await expect(french).toBeInViewport({ ratio: 1 });
	await expect(page).toHaveURL(/\/settings\b/);
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	expect(await sentLocales(page)).toEqual(["fr"]);
	// The texts above it may wrap differently.
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	const moved = ((await french.boundingBox())?.y ?? 0) - top;
	expect(Math.abs(moved)).toBeLessThan(100);

	await page.reload();
	await expect(french).toHaveValue("fr");
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	expect(await sentLocales(page)).toEqual(["fr"]);
	// Only a change of language takes the focus.
	await expect(french).not.toBeFocused();

	await french.selectOption("English");
	await expect(english).toBeFocused();
	await expect(page.locator("html")).toHaveAttribute("lang", "en");
	expect(await sentLocales(page)).toEqual(["en"]);

	expect(errors).toEqual([]);
});

test("the app still renders when sending the language fails", async ({
	page,
}) => {
	const warnings: string[] = [];
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "warning") warnings.push(msg.text());
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));

	await page.goto("/?mockLocaleError=1");
	await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
	await expect
		.poll(() => warnings.filter((w) => w.includes("set_locale failed")).length)
		.toBe(1);
	expect(errors).toEqual([]);
});
