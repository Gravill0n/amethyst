import { expect, type Page, test } from "@playwright/test";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

/** English until the page switches language itself. */
async function useEnglish(page: Page) {
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
}

async function tick(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(() =>
		(window as unknown as { __mockTick: () => Promise<void> }).__mockTick(),
	);
}

async function noHorizontalScroll(page: Page) {
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth <= window.innerWidth,
		),
	).toBe(true);
}

/** Body rows: the header row has no cells. */
function hintRows(page: Page) {
	return page.getByRole("row").filter({ has: page.getByRole("cell") });
}

/** The seeded hints, opened from the overview header link. */
async function openHints(page: Page, params = "") {
	await page.goto(`/?mockRooms=1&mockActive=1${params}`);
	await page.getByRole("link", { name: "Hints (5)" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/hints$/);
	await expect(page.getByRole("heading", { name: "Hints" })).toBeVisible();
}

async function seededTable(page: Page) {
	for (const col of [
		"Receiving player",
		"Item",
		"Finding player",
		"Location",
		"Status",
	])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	const rows = hintRows(page);
	await expect(rows).toHaveCount(7);

	// Unfound first; found rows say so in text.
	await expect(rows.nth(5).getByRole("cell").nth(4)).toHaveText("Found");
	await expect(rows.nth(6).getByRole("cell").nth(4)).toHaveText("Found");

	const mach = rows.filter({ hasText: "Mach Bike" });
	await expect(mach.getByRole("cell").nth(0)).toContainText(
		"Gravi_Emerald for you",
	);
	await expect(mach.getByRole("cell").nth(2)).not.toContainText("against");
	await expect(mach.getByRole("cell").nth(4)).toHaveText(
		"Not found · Priority",
	);

	const morph = rows.filter({ hasText: "Morph Ball" });
	await expect(morph.getByRole("cell").nth(0)).not.toContainText("for you");
	await expect(morph.getByRole("cell").nth(2)).toContainText(
		"Gravi_Emerald against you",
	);
	await expect(morph.getByRole("cell").nth(4)).toHaveText(
		"Not found · No priority",
	);

	// Between two of your slots: both marks.
	const glove = rows.filter({ hasText: "Progressive Glove" });
	await expect(glove.getByRole("cell").nth(0)).toContainText("for you");
	await expect(glove.getByRole("cell").nth(2)).toContainText("against you");

	const hook = rows.filter({ hasText: "Hookshot" });
	await expect(hook.getByRole("cell").nth(3)).toContainText(
		"Swamp Palace - Big Chest Entrance: Misery Mire",
	);
	await expect(hook.getByRole("cell").nth(4)).toHaveText(
		"Not found · Unspecified",
	);

	// Item colour from its flags (trap), with the kind for screen readers.
	const trap = rows.filter({ hasText: "Ice Trap" });
	await expect(trap.getByRole("cell").nth(1)).toContainText("Ice Trap (trap)");
	await expect(trap.getByTitle("trap", { exact: true })).toHaveClass(
		/text-red-600/,
	);
	await expect(trap.getByRole("cell").nth(4)).toHaveText("Not found · Avoid");
}

test("hints page lists hints for and against your slots, live, in EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	await seededTable(page);
	await noHorizontalScroll(page);

	await tick(page);
	await expect(hintRows(page)).toHaveCount(7);

	await page.getByRole("button", { name: "FR" }).click();
	await expect(page.getByRole("heading", { name: "Indices" })).toBeVisible();
	for (const col of ["Joueur qui reçoit", "Joueur qui trouve", "Lieu", "État"])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	await expect(page.getByText("pour vous").first()).toBeVisible();
	await expect(page.getByText("contre vous").first()).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Non trouvé · Prioritaire" }),
	).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Trouvé", exact: true }),
	).toHaveCount(2);
	await expect(page.getByText("Entrée : Misery Mire")).toBeVisible();

	await page.getByRole("link", { name: "Retour au salon" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(page.getByRole("link", { name: "Indices (5)" })).toBeVisible();
	expect(errors).toEqual([]);
});

test("no hints shows an empty state", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await page.goto("/?mockRooms=1&mockActive=1&mockHints=0");
	await page.getByRole("link", { name: "Hints (0)" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/hints$/);
	await expect(page.getByText("No hints yet")).toBeVisible();
	await expect(page.getByRole("table")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("hosted room shows the same hints", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page, "&mockWebTracker=1");
	await seededTable(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});
