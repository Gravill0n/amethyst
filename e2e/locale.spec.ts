import { expect, test } from "@playwright/test";

test("language switch moves the header to French and survives a reload", async ({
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

	await page.goto("/");
	await expect(page.getByRole("group", { name: "Language" })).toBeVisible();
	await expect(page.locator("html")).toHaveAttribute("lang", "en");

	await page.getByRole("button", { name: "FR" }).click();

	const french = page.getByRole("group", { name: "Langue" });
	await expect(french).toBeVisible();
	await expect(page.getByRole("button", { name: "FR" })).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");

	await page.reload();
	await expect(french).toBeVisible();
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");

	expect(errors).toEqual([]);
});
