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

/** One atomic read of every slot row's cells: [player, game, state, checks, goal, activity, items]. */
async function table(page: Page) {
	return slotRows(page).evaluateAll((rows) =>
		rows.map((r) =>
			[...r.querySelectorAll("th, td")].map((c) => c.textContent ?? ""),
		),
	);
}

function percent(checks: string) {
	const [done, total] = checks.split("/").map(Number);
	return total > 0 ? done / total : -1;
}

/** The mock room has 2 of yours (Gravi_Emerald, Gravi_Zelda). */
const MINE = 2;

/** Yours (items ≠ "—") first, then each group in `ok(prev, next)` order. */
async function expectOrder(
	page: Page,
	ok: (a: string[], b: string[]) => boolean,
) {
	const rows = await table(page);
	const mine = rows.filter((r) => r[6] !== "—");
	expect(mine).toHaveLength(MINE);
	expect(rows.slice(0, MINE)).toEqual(mine);
	for (const group of [rows.slice(0, MINE), rows.slice(MINE)])
		for (let i = 1; i < group.length; i++)
			expect(ok(group[i - 1], group[i]), `${group[i - 1]} → ${group[i]}`).toBe(
				true,
			);
}

const ITEMS_EN = /^\d+ · .+ from .+$/;

test("sorts by header, pins your slots, shows items received, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	// Only the first load: the FR switch below must survive its reload.
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(slotRows(page)).toHaveCount(12);

	const header = (name: string) =>
		page.getByRole("columnheader", { name, exact: true });
	await expect(header("Your slots")).toBeVisible();
	await expect(header("Others")).toBeVisible();
	await expect(header("Player")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Connection")).not.toHaveAttribute("aria-sort");
	await expectOrder(page, (a, b) => a[0].localeCompare(b[0]) <= 0);

	const rows = await table(page);
	for (const r of rows.slice(0, MINE)) expect(r[6]).toMatch(ITEMS_EN);
	for (const r of rows.slice(MINE)) expect(r[6]).toBe("—");

	await header("Checks").getByRole("button").click();
	await expect(header("Checks")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Player")).toHaveAttribute("aria-sort", "none");
	await expectOrder(page, (a, b) => percent(a[3]) <= percent(b[3]));
	await header("Checks").getByRole("button").click();
	await expect(header("Checks")).toHaveAttribute("aria-sort", "descending");
	await expectOrder(page, (a, b) => percent(a[3]) >= percent(b[3]));

	await header("Game").getByRole("button").focus();
	await page.keyboard.press("Enter");
	await expect(header("Game")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Checks")).toHaveAttribute("aria-sort", "none");
	await expectOrder(page, (a, b) => a[1].localeCompare(b[1]) <= 0);

	// A tick adds an item to your slots.
	const count = async () => Number((await table(page))[0][6].split(" ")[0]);
	const before = await count();
	await expect.poll(count).toBeGreaterThan(before);
	expect((await table(page))[0][6]).toMatch(ITEMS_EN);

	await page.reload();
	await expect(slotRows(page)).toHaveCount(12);
	await expect(header("Game")).toHaveAttribute("aria-sort", "ascending");
	await expectOrder(page, (a, b) => a[1].localeCompare(b[1]) <= 0);
	await noHorizontalScroll(page);

	await page.getByRole("button", { name: "FR" }).click();
	await expect(header("Vos emplacements")).toBeVisible();
	await expect(header("Autres joueurs")).toBeVisible();
	await expect(header("Objets reçus")).toBeVisible();
	await expect(header("Jeu")).toHaveAttribute("aria-sort", "ascending");
	const fr = await table(page);
	for (const r of fr.slice(0, MINE)) expect(r[6]).toMatch(/^\d+ · .+ de .+$/);
	for (const r of fr.slice(MINE)) expect(r[6]).toBe("—");
	await noHorizontalScroll(page);

	expect(errors).toEqual([]);
});
