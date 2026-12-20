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

async function mockCalls(page: Page) {
	return page.evaluate(
		() =>
			(
				window as unknown as {
					__mockIpcCalls: { cmd: string; args: unknown }[];
				}
			).__mockIpcCalls,
	);
}

test("setup: field errors, probe errors, then save three slots", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");

	const server = page.getByLabel("Server (host:port)");
	const password = page.getByLabel("Password (optional)");
	const slot = page.getByLabel("One slot name in the room");
	const find = page.getByRole("button", { name: "Find slots" });

	await expect(password).toHaveAttribute("type", "password");
	await expect(password).toHaveAttribute("autocomplete", "off");

	// 1. Empty form: required errors under their fields.
	await find.click();
	await expect(server).toHaveAccessibleDescription("This field is required.");
	await expect(slot).toHaveAccessibleDescription("This field is required.");

	// 2. Port out of range, blocked client-side.
	await server.fill("localhost:99999");
	await find.click();
	await expect(server).toHaveAccessibleDescription(
		"The port must be between 1 and 65535.",
	);
	expect((await mockCalls(page)).filter((c) => c.cmd === "probe_room")).toEqual(
		[],
	);

	// 3. Wrong password.
	await server.fill("localhost:38281");
	await password.fill("wrong");
	await slot.fill("G");
	await find.click();
	await expect(page.getByRole("alert")).toHaveText(
		"Wrong password for this room.",
	);
	await expect(server).toHaveValue("localhost:38281");

	// 4. Unknown slot.
	await password.fill("secret");
	await slot.fill("nobody");
	await find.click();
	await expect(page.getByRole("alert")).toHaveText(
		"Slot not found in this room.",
	);

	// 5. Valid probe → step 2.
	await slot.fill("Gravi_Emerald");
	await find.click();
	const slots = page.getByRole("group", { name: "Tick your slots" });
	await expect(slots.getByRole("checkbox")).toHaveCount(12);
	const known = slots.getByRole("checkbox", { name: /^Gravi_Emerald/ });
	await expect(known).toBeChecked();
	await expect(slots.getByRole("checkbox", { checked: true })).toHaveCount(1);

	const save = page.getByRole("button", { name: "Save room" });
	await known.uncheck();
	await expect(save).toBeDisabled();
	await known.check();
	await slots.getByRole("checkbox", { name: /^Ash/ }).check();
	await slots.getByRole("checkbox", { name: /^Misty/ }).check();
	await page.getByLabel("Room name (optional)").fill("Sunday run");
	await save.click();

	await expect(page).toHaveURL(/\/room\/room-\d+$/);
	const saved = (await mockCalls(page)).find((c) => c.cmd === "save_room");
	expect(saved?.args).toMatchObject({
		input: {
			name: "Sunday run",
			server: "localhost:38281",
			password: "secret",
			known_slot: "Gravi_Emerald",
			seed_name: "MOCKSEED",
			my_slots: ["Gravi_Emerald", "Ash", "Misty"],
		},
	});

	await page.getByRole("link", { name: "Back to rooms" }).click();
	const row = page.getByRole("listitem", { name: "Sunday run" });
	await expect(row).toContainText("Active");
	await expect(row).toContainText("3 of your slots");
	await expect(
		row.getByRole("img", { name: "Password protected" }),
	).toBeVisible();

	expect(errors).toEqual([]);
});

test("setup: no keyring saves nothing, then saving without a password works", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");

	await page.getByLabel("Server (host:port)").fill("wss://localhost:38281");
	await page.getByLabel("Password (optional)").fill("nokeyring");
	await page.getByLabel("One slot name in the room").fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find slots" }).click();
	await page.getByRole("button", { name: "Save room" }).click();
	await expect(page.getByRole("alert")).toContainText(
		"No system keyring available",
	);
	await expect(page).toHaveURL(/\/rooms\/new$/);

	await page.getByRole("button", { name: "Back" }).click();
	await expect(page.getByLabel("Server (host:port)")).toHaveValue(
		"wss://localhost:38281",
	);
	await page.getByLabel("Password (optional)").fill("");
	await page.getByRole("button", { name: "Find slots" }).click();
	await page.getByRole("button", { name: "Save room" }).click();
	await expect(page).toHaveURL(/\/room\/room-\d+$/);

	await page.getByRole("link", { name: "Back to rooms" }).click();
	// Only the passwordless save landed; its name defaults to the seed.
	await expect(page.getByRole("listitem")).toHaveCount(1);
	const row = page.getByRole("listitem", { name: "MOCKSEED" });
	await expect(row).toContainText("Active");
	await expect(
		row.getByRole("img", { name: "Password protected" }),
	).toHaveCount(0);

	expect(errors).toEqual([]);
});

test("setup: French pass", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/rooms/new");

	await page.getByRole("button", { name: "Trouver les emplacements" }).click();
	await expect(
		page.getByLabel("Serveur (hôte:port)"),
	).toHaveAccessibleDescription("Ce champ est obligatoire.");
	await page.getByLabel("Serveur (hôte:port)").fill("localhost:0");
	await page.getByLabel("Mot de passe (facultatif)").fill("wrong");
	await page.getByLabel("Un nom d'emplacement du salon").fill("x");
	await page.getByRole("button", { name: "Trouver les emplacements" }).click();
	await expect(
		page.getByLabel("Serveur (hôte:port)"),
	).toHaveAccessibleDescription("Le port doit être compris entre 1 et 65535.");
	await page.getByLabel("Serveur (hôte:port)").fill("localhost:38281");
	await page.getByRole("button", { name: "Trouver les emplacements" }).click();
	await expect(page.getByRole("alert")).toHaveText(
		"Mot de passe incorrect pour ce salon.",
	);
	await page.getByLabel("Un nom d'emplacement du salon").fill("nobody");
	await page.getByLabel("Mot de passe (facultatif)").fill("");
	await page.getByRole("button", { name: "Trouver les emplacements" }).click();
	await expect(page.getByRole("alert")).toHaveText(
		"Emplacement introuvable dans ce salon.",
	);
	await page.getByLabel("Un nom d'emplacement du salon").fill("Gravi_Emerald");
	await page.getByLabel("Mot de passe (facultatif)").fill("nokeyring");
	await page.getByRole("button", { name: "Trouver les emplacements" }).click();
	await expect(
		page.getByRole("group", { name: "Cochez vos emplacements" }),
	).toBeVisible();
	await page.getByRole("button", { name: "Enregistrer le salon" }).click();
	await expect(page.getByRole("alert")).toContainText(
		"Aucun trousseau système disponible",
	);

	// Strip the mock's fixture data (slot and game names) before looking for English.
	const text = (await page.locator("main").textContent()) ?? "";
	for (const word of ["Tick", "Save", "Back", "slots", "keyring", "Room name"])
		expect(text).not.toContain(word);

	expect(errors).toEqual([]);
});
