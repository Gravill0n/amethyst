import { expect, type Page, test } from "@playwright/test";

const ROOM = "/room/room-1";
const MOCK = "mockRooms=1&mockActive=1&mockTicks=0&mockSlotLock=1";

async function open(page: Page, path: string, locale = "en") {
	await page.addInitScript((l) => {
		localStorage.setItem("PARAGLIDE_LOCALE", l);
	}, locale);
	await page.goto(path);
}

test("a locked game says what it needs, and is left out of the totals", async ({
	page,
}) => {
	await open(page, `${ROOM}?${MOCK}`);
	// Gravi_Zelda's 3 checks in logic don't count.
	await expect(page.getByRole("main")).toContainText(
		"5 checks in logic in your game. 1 game is locked.",
	);
	const row = page.getByRole("row", { name: /^Gravi_Zelda/ });
	await expect(row).toContainText("Needs “Unlock Gravi_Zelda”.");
	await expect(row.getByText("Locked", { exact: true })).toBeVisible();
	await expect(page.getByRole("row", { name: /^Misty/ })).toContainText(
		"Locked",
	);
	await expect(page.getByRole("row", { name: /^Ash/ })).toContainText(
		"2 of 4 unlocked",
	);
	const games = page.getByRole("navigation").first();
	await expect(
		games.getByRole("link", { name: /^Gravi_Zelda.*Locked/ }),
	).toBeVisible();
	await expect(
		games.getByRole("link", { name: /^Ash.*2 of 4 unlocked/ }),
	).toBeVisible();
});

test("the unlock of a locked game can be hinted from its page", async ({
	page,
}) => {
	await open(page, `${ROOM}/slot/Gravi_Zelda?${MOCK}`);
	const main = page.getByRole("main");
	await expect(main).toContainText("Locked. Needs “Unlock Gravi_Zelda”.");
	await expect(main.getByText("The goal is in logic")).toHaveCount(0);
	await main
		.getByRole("link", { name: "Request a hint for Unlock Gravi_Zelda" })
		.click();
	await expect(page).toHaveURL(/\/slot\/Ash/);
	const dialog = page.getByRole("dialog");
	await expect(dialog.getByLabel("Name", { exact: true })).toHaveValue(
		"Unlock Gravi_Zelda",
	);
	await dialog.getByRole("button", { name: "Request hint" }).click();
	await page.keyboard.press("Escape");
	// The server answers.
	await page.evaluate("window.__mockTick()");
	await expect(main.getByRole("row", { name: /^Gravi_Zelda/ })).toContainText(
		"Hinted: Mock Check (Unlock Gravi_Zelda), in Misty's world.",
	);
});

test("the SlotLock slot lists its games instead of checks, locked ones first", async ({
	page,
}) => {
	await open(page, `${ROOM}/slot/Ash?${MOCK}`);
	const main = page.getByRole("main");
	await expect(main.getByRole("status").first()).toHaveText("2 of 4 unlocked");
	await expect(main.getByRole("rowheader")).toHaveText([
		/^Gravi_Zelda/,
		/^Misty/,
		/^Gravi_Emerald/,
		/^Brock/,
	]);
	await expect(main.getByRole("row", { name: /^Misty/ })).toContainText(
		"Hinted: Sanctuary, in Link's world.",
	);
	await expect(main.getByRole("row", { name: /^Brock/ })).toContainText(
		"from Gravi_Emerald",
	);
	await expect(main.getByText("Checks", { exact: true })).toHaveCount(0);
});
