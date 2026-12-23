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
	await page.getByRole("tab", { name: "Details" }).click();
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
	await expect(page.getByText(/^Showing the first/)).toHaveCount(0);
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
	await page.getByRole("tab", { name: "Détails" }).click();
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

test("choose a slot's pack and variant: no pack, a listed pack, automatic; EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	const chat = page.getByRole("region", { name: "Room chat" });
	const row = page.getByRole("row", { name: /^Gravi_Emerald/ });
	const logicCell = row.getByRole("cell").nth(3);
	await expect(chat.getByRole("listitem").first()).toBeVisible();
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();

	const pack = page.getByLabel("Pack", { exact: true });
	const variant = page.getByLabel("Variant", { exact: true });
	const save = page.getByRole("button", { name: "Save" });
	await expect(pack).toHaveValue("auto");
	await expect(pack.locator("option").first()).toHaveText(
		"Automatic (Pokémon Emerald AP Tracker)",
	);
	// The matching pack is listed first, the variant select only shows for a pack.
	await expect(pack.locator("option").nth(2)).toHaveText(
		"Pokémon Emerald AP Tracker",
	);
	await expect(variant).toHaveCount(0);
	await expect(save).toBeDisabled();
	// The header names the variant, not its uid.
	await expect(
		page.getByText(/^Pack: .+ · variant Map Tracker \(Horizontal\)$/),
	).toBeVisible();

	// No pack: the slot shows "No logic", here and in the overview; the room restarted.
	await pack.selectOption({ label: "No pack" });
	await save.click();
	await expect(page.getByText("No logic").first()).toBeVisible();
	await expect(save).toBeDisabled();
	await page.getByRole("link", { name: "Back to the room" }).click();
	await expect(logicCell).toHaveText("No logic");
	await expect(chat).toContainText("No messages yet");

	// A listed pack (not the game's) with its second variant, saved from the keyboard.
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	await pack.selectOption({ label: "Pokemon Platinum Archipelago" });
	await expect(variant).toHaveValue("standard");
	await variant.selectOption({ label: "Map Tracker (Vertical)" });
	await variant.focus();
	await page.keyboard.press("Tab");
	await expect(save).toBeFocused();
	await page.keyboard.press("Enter");
	const header = page.getByText(
		/^Pack: Pokemon Platinum Archipelago 2\.2\.1 · variant Map Tracker \(Vertical\)$/,
	);
	await expect(header).toBeVisible();
	await expect(page.getByText("No logic")).toHaveCount(0);
	await noHorizontalScroll(page);

	// Saved choices survive a reload.
	await page.reload();
	await expect(header).toBeVisible();
	await expect(pack).toHaveValue("pokemon_platinum_ap");
	await expect(variant).toHaveValue("var_vertical");

	// French labels.
	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await expect(page.getByLabel("Variante", { exact: true })).toHaveValue(
		"var_vertical",
	);
	const packFr = page.getByLabel("Pack", { exact: true });
	await expect(packFr.locator("option").first()).toHaveText(
		"Automatique (Pokémon Emerald AP Tracker)",
	);
	await expect(
		page.getByText(/· variante Map Tracker \(Vertical\)$/),
	).toBeVisible();

	// Automatic goes back to the matched pack.
	await packFr.selectOption("auto");
	await expect(page.getByLabel("Variante", { exact: true })).toHaveCount(0);
	await page.getByRole("button", { name: "Enregistrer" }).click();
	await expect(
		page.getByText(
			/^Pack : Pokémon Emerald AP Tracker .+ · variante Map Tracker \(Horizontal\)$/,
		),
	).toBeVisible();
	expect(errors).toEqual([]);
});

test("a failed pack save shows an alert and leaves the chooser usable, EN and FR", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockSetPackError=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	const pack = page.getByLabel("Pack", { exact: true });
	await pack.selectOption({ label: "No pack" });
	await page.getByRole("button", { name: "Save" }).click();
	await expect(page.getByRole("alert")).toContainText(
		"Could not save the pack choice: mock: set_slot_pack failed",
	);
	await expect(pack).toBeEnabled();
	await expect(pack).toHaveValue("none");
	await expect(page.getByRole("button", { name: "Save" })).toBeEnabled();
	// Nothing was saved: the header still shows the automatic pack.
	await expect(
		page.getByText(/^Pack: Pokémon Emerald AP Tracker /),
	).toBeVisible();

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await pack.selectOption({ label: "Pokemon Platinum Archipelago" });
	const variant = page.getByLabel("Variante", { exact: true });
	await page.getByRole("button", { name: "Enregistrer" }).click();
	await expect(page.getByRole("alert")).toContainText(
		"Impossible d'enregistrer le choix du pack : mock: set_slot_pack failed",
	);
	await expect(pack).toBeEnabled();
	await expect(variant).toBeEnabled();
	await expect(page.getByRole("button", { name: "Enregistrer" })).toBeEnabled();
});

test("pack errors show the pack's total and say when only the first ones are listed", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=ManyErrors");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	await page.getByText(/^Pack errors \(143\)$/).click();
	await expect(
		page.getByText("Showing the first 20 distinct errors."),
	).toBeVisible();
	await expect(page.locator("details li")).toHaveCount(20);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await page.getByText(/^Erreurs du pack \(143\)$/).click();
	await expect(
		page.getByText("Affichage des 20 premières erreurs distinctes."),
	).toBeVisible();
	// No React key warning, even if two messages were the same.
	expect(errors).toEqual([]);
});

test("a pack that maps nothing shows No logic next to the pack line", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=NoPackLoaded");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	const line = page.getByText(/^Pack: Pokémon Emerald AP Tracker /);
	await expect(line).toBeVisible();
	await expect(line.getByText("No logic")).toBeVisible();
	for (const label of ["In logic", "Sequence break", "Inspect", "Out of logic"])
		await expect(
			page.getByRole("region", { name: /^Missing locations/ }).getByText(label),
		).toHaveCount(0);
	expect(errors).toEqual([]);
});
