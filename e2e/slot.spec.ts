import { expect, type Page, test } from "@playwright/test";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

async function useLocale(page: Page, locale: "en" | "fr") {
	await page.addInitScript((l) => {
		localStorage.setItem("PARAGLIDE_LOCALE", l);
	}, locale);
}

async function noHorizontalScroll(page: Page) {
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth <= window.innerWidth,
		),
	).toBe(true);
}

function list(page: Page, heading: RegExp) {
	return page.getByRole("region", { name: heading }).getByRole("listitem");
}

test("your slots open their page: with a pack, without one, and others' get an alert", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	// Only your slots link to their page.
	await expect(
		page.getByRole("link", { name: "Ash", exact: true }),
	).toHaveCount(0);

	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald$/);
	await expect(
		page.getByRole("heading", { name: "Gravi_Emerald" }),
	).toBeVisible();
	await expect(
		page.getByText(/^Pack: Pokémon Emerald AP Tracker .+ · variant /),
	).toBeVisible();
	await expect(list(page, /^Received items/).first()).toHaveText(
		/Acro Bike\s*×1/,
	);
	const missing = list(page, /^Missing locations/);
	await expect(missing.first()).toContainText("In logic");
	for (const label of ["Sequence break", "Inspect", "Out of logic"])
		await expect(missing.filter({ hasText: label }).first()).toBeVisible();
	await expect(page.getByText("No logic")).toHaveCount(0);
	// Errors start collapsed.
	const errorsBlock = page.getByText(/^Pack errors \(1\)/);
	await expect(errorsBlock).toBeVisible();
	await expect(page.getByText("AutoTracker:AddMemoryWatch")).toBeHidden();
	await noHorizontalScroll(page);

	await page.getByRole("link", { name: "Back to the room" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);

	await page.getByRole("link", { name: "Gravi_Zelda" }).click();
	await expect(
		page.getByRole("heading", { name: "Gravi_Zelda" }),
	).toBeVisible();
	await expect(page.getByText("No logic").first()).toBeVisible();
	await expect(page.getByText("/home/player/PopTracker/packs")).toBeVisible();
	await expect(list(page, /^Received items/)).toHaveCount(3);
	const plain = list(page, /^Missing locations/);
	await expect(plain.first()).toBeVisible();
	for (const label of ["In logic", "Sequence break", "Inspect", "Out of logic"])
		await expect(plain.filter({ hasText: label })).toHaveCount(0);
	await noHorizontalScroll(page);

	await page.goto("/room/room-1/slot/Ash");
	await expect(page.getByRole("alert")).toContainText("isn't one of yours");
	expect(errors).toEqual([]);
});

test("slot page in French", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page.getByText(/^Pack : .+ · variante /)).toBeVisible();
	await expect(
		page.getByRole("heading", { name: "Objets reçus" }),
	).toBeVisible();
	await expect(list(page, /^Emplacements manquants/).first()).toContainText(
		"Dans la logique",
	);
	await expect(
		page.getByRole("link", { name: "Retour au salon" }),
	).toBeVisible();

	await page.goto("/room/room-1/slot/Gravi_Zelda");
	await expect(page.getByText("Aucune logique").first()).toBeVisible();

	await page.goto("/room/room-1/slot/Ash");
	await expect(page.getByRole("alert")).toContainText("n'est pas à vous");
	expect(errors).toEqual([]);
});
