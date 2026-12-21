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

test("empty state, then delete one room and open the other", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");

	await page.goto("/?mockRooms=0");
	await expect(
		page.getByRole("heading", { name: "No saved rooms yet" }),
	).toBeVisible();
	await expect(page.getByRole("link", { name: "Add room" })).toBeVisible();

	await page.goto("/?mockRooms=2");
	const rows = page.getByRole("listitem");
	await expect(rows).toHaveCount(2);
	const room1 = page.getByRole("listitem", { name: "Room 1" });
	const room2 = page.getByRole("listitem", { name: "Room 2" });
	await expect(room1).toContainText("archipelago.gg:38280");
	await expect(room1).toContainText("SEED1");
	await expect(room1).toContainText("2 of your slots");
	await expect(
		room1.getByRole("img", { name: "Password protected" }),
	).toBeVisible();
	await expect(room2).toContainText("archipelago.gg:38281");
	await expect(room2).toContainText("SEED2");
	await expect(
		room2.getByRole("img", { name: "Password protected" }),
	).toHaveCount(0);

	await page.getByRole("button", { name: "Delete Room 1" }).click();
	const dialog = page.getByRole("dialog", { name: "Delete Room 1?" });
	await expect(dialog).toBeVisible();
	await dialog.getByRole("button", { name: "Delete" }).click();
	await expect(room1).toHaveCount(0);
	await expect(rows).toHaveCount(1);
	const calls = await page.evaluate(
		() =>
			(window as unknown as { __mockIpcCalls: { cmd: string }[] })
				.__mockIpcCalls,
	);
	expect(calls).toContainEqual({ cmd: "delete_room", args: { id: "room-1" } });

	await page.getByRole("link", { name: "Open Room 2" }).click();
	await expect(page).toHaveURL(/\/room\/room-2$/);

	expect(errors).toEqual([]);
});

test("cancelling the confirmation keeps the room", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("button", { name: "Delete Room 1" }).click();
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(page.getByRole("dialog")).toHaveCount(0);
	await expect(page.getByRole("listitem", { name: "Room 1" })).toBeVisible();
});

test("an unavailable keyring shows a warning after delete", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockNoKeyring=1");
	await page.getByRole("button", { name: "Delete Room 1" }).click();
	await page
		.getByRole("dialog")
		.getByRole("button", { name: "Delete" })
		.click();
	await expect(page.getByRole("alert")).toContainText("system keyring");
	await expect(
		page.getByRole("heading", { name: "No saved rooms yet" }),
	).toBeVisible();
});

const ENGLISH = [
	"Rooms",
	"Add room",
	"No saved rooms",
	"Server",
	"Seed",
	"of your slots",
	"Active",
	"Open",
	"Delete",
	"Cancel",
	"Password",
];

test("French pass shows no English", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");

	await page.goto("/?mockRooms=0");
	await expect(
		page.getByRole("heading", { name: "Aucun salon enregistré" }),
	).toBeVisible();
	await expect(
		page.getByRole("link", { name: "Ajouter un salon" }),
	).toBeVisible();
	let text = (await page.locator("body").textContent()) ?? "";
	for (const word of ENGLISH) expect(text).not.toContain(word);

	// The first load opens the active room; go back to the list.
	await page.goto("/?mockRooms=2&mockActive=1");
	await page.getByRole("link", { name: "Retour aux salons" }).click();
	const room1 = page.getByRole("listitem", { name: "Room 1" });
	await expect(room1).toContainText("2 de vos emplacements");
	await expect(room1).toContainText("Actif");
	await expect(
		room1.getByRole("img", { name: "Protégé par mot de passe" }),
	).toBeVisible();
	await page.getByRole("button", { name: "Supprimer Room 1" }).click();
	await expect(
		page.getByRole("dialog", { name: "Supprimer Room 1 ?" }),
	).toBeVisible();
	// Strip the mock's fixture data (room names) before looking for English.
	text = ((await page.locator("body").textContent()) ?? "").replaceAll(
		/Room \d/g,
		"",
	);
	for (const word of ENGLISH) expect(text).not.toContain(word);

	expect(errors).toEqual([]);
});
