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

/** Body rows: the ones with a player row header. */
function slotRows(page: Page) {
	return page.getByRole("row").filter({ has: page.getByRole("rowheader") });
}

/** The `done` part of a row's "done/total" checks cell. */
async function done(page: Page, player: RegExp) {
	const text = await page
		.getByRole("row", { name: player })
		.getByRole("cell")
		.nth(2)
		.textContent();
	return Number(text?.split("/")[0]);
}

async function noHorizontalScroll(page: Page) {
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth <= window.innerWidth,
		),
	).toBe(true);
}

test("active room opens live, disconnects, stays off after reload, reopens", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");

	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(slotRows(page)).toHaveCount(12);
	for (const col of [
		"Player",
		"Game",
		"Connection",
		"Checks",
		"Goal",
		"Last activity",
	])
		await expect(page.getByRole("columnheader", { name: col })).toBeVisible();
	await expect(page.getByRole("row", { name: /^Ash/ })).toContainText(
		"Super Metroid",
	);

	const before = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	const ticked = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(ticked);

	await expect(page.getByRole("row", { name: /^Misty/ })).toContainText(
		/Reconnecting in \d+s/,
	);
	await expect(page.getByRole("row", { name: /^Zelda/ })).toContainText(
		"Refused: InvalidSlot",
	);
	await expect(
		page.getByRole("row", { name: /^Gary/ }).getByRole("cell").nth(3),
	).toHaveText("Goal");
	await expect(
		page
			.getByRole("row", { name: /^Gravi_Emerald/ })
			.getByRole("cell")
			.nth(4),
	).toHaveText("—");
	await expect(
		page.getByRole("row", { name: /^Ash/ }).getByRole("cell").nth(4),
	).toHaveText(/minutes ago/);
	await expect(page.getByText("Connected 10/12")).toBeVisible();
	await noHorizontalScroll(page);

	await page.getByRole("button", { name: "Disconnect" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	const room = page.getByRole("listitem", { name: "Room 1" });
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Active");

	await page.reload();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Active");

	await page.getByRole("link", { name: "Open Room 1" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(slotRows(page)).toHaveCount(12);

	expect(errors).toEqual([]);
});

test("password banners keep the table live, in EN and FR", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await expect(page.getByRole("alert")).toHaveText(
		"Password rejected: remove this room and add it again.",
	);
	await expect(slotRows(page)).toHaveCount(12);
	const before = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText("Password unavailable");
	await expect(slotRows(page)).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("French overview", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await expect(page.getByRole("alert")).toContainText("Mot de passe refusé");
	await expect(
		page.getByRole("columnheader", { name: "Dernière activité" }),
	).toBeVisible();
	await expect(page.getByRole("row", { name: /^Misty/ })).toContainText(
		/Reconnexion dans \d+ s/,
	);
	await expect(page.getByRole("row", { name: /^Zelda/ })).toContainText(
		"Refusé : InvalidSlot",
	);
	await expect(page.getByText("Connectés 10/12")).toBeVisible();
	await expect(page.getByRole("button", { name: "Déconnecter" })).toBeVisible();

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText(
		"Mot de passe indisponible",
	);
	expect(errors).toEqual([]);
});
