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

test("language switch moves the app to French and survives a reload", async ({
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

	await page.goto("/settings");
	await expect(page.getByRole("group", { name: "Language" })).toBeVisible();
	await expect(page.locator("html")).toHaveAttribute("lang", "en");
	expect(await sentLocales(page)).toEqual(["en"]);

	await page.getByRole("button", { name: "FR" }).click();

	const french = page.getByRole("group", { name: "Langue" });
	await expect(french).toBeVisible();
	await expect(page.getByRole("button", { name: "FR" })).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	expect(await sentLocales(page)).toEqual(["fr"]);

	await page.reload();
	await expect(french).toBeVisible();
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	expect(await sentLocales(page)).toEqual(["fr"]);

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
