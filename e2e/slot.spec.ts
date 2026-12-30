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

type Call = { cmd: string; args: Record<string, unknown> };
type Invoke = (cmd: string, ...rest: unknown[]) => Promise<unknown>;
type MockWindow = {
	__mockTick: () => Promise<void>;
	__mockIpcCalls: Call[];
	__TAURI_INTERNALS__: { invoke: Invoke };
	__finishSave: () => void;
};

const EMERALD =
	"/room/room-1/slot/Gravi_Emerald?view=details&mockRooms=1&mockActive=1";

function calls(page: Page, cmd: string) {
	return page.evaluate(
		(c) =>
			(window as unknown as MockWindow).__mockIpcCalls
				.filter((x) => x.cmd === c)
				.map((x) => x.args),
		cmd,
	);
}

/** One overview event, and the page drawn with the data it reloaded (one more level in logic). */
async function tickAndReload(page: Page) {
	const inLogic = list(
		page,
		/^(Missing locations|Emplacements manquants)/,
	).getByText(/^(In logic|Dans la logique)$/);
	await expect(inLogic.first()).toBeVisible();
	const before = await inLogic.count();
	await page.evaluate(() => (window as unknown as MockWindow).__mockTick());
	await expect.poll(() => inLogic.count()).toBeGreaterThan(before);
}

test("silence a slot: kept after leaving the page and after a reload, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const section = page.getByRole("region", { name: "Notifications" });
	const silence = section.getByRole("checkbox", { name: "Silence this slot" });
	await expect(silence).not.toBeChecked();
	await silence.focus();
	await page.keyboard.press("Space");
	await expect(silence).toBeChecked();
	await expect(silence).toBeFocused();
	expect(await calls(page, "set_slot_muted")).toEqual([
		{ name: "Gravi_Emerald", muted: true },
	]);

	await page.getByRole("tab", { name: "Tracker" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	await expect(silence).toBeChecked();
	await page.getByRole("link", { name: "Back to the room" }).click();
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	await expect(silence).toBeChecked();

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	const silenceFr = section.getByRole("checkbox", {
		name: "Mettre cet emplacement en sourdine",
	});
	await expect(silenceFr).toBeChecked();
	await silenceFr.click();
	await expect(silenceFr).not.toBeChecked();
	await page.reload();
	await expect(silenceFr).not.toBeChecked();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("the silence checkbox doesn't flicker back when the page reloads during the save", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const silence = page.getByRole("checkbox", { name: "Silence this slot" });
	await expect(silence).not.toBeChecked();
	// Holds the save until `__finishSave`.
	await page.evaluate(() => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			if (cmd === "set_slot_muted")
				await new Promise<void>((done) => {
					w.__finishSave = done;
				});
			return invoke(cmd, ...rest);
		};
	});
	await silence.click();
	await tickAndReload(page);
	expect(await silence.isChecked()).toBe(true);
	await page.evaluate(() => (window as unknown as MockWindow).__finishSave());
	await expect
		.poll(async () => (await calls(page, "set_slot_muted")).length)
		.toBe(1);
	await tickAndReload(page);
	expect(await silence.isChecked()).toBe(true);
});

test("pick a slot's goal from the list, then go back to the automatic one, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const section = page.getByRole("region", { name: "Notifications" });
	const goal = section.getByLabel("Goal location");
	const set = section.getByRole("button", { name: "Set goal" });
	const auto = section.getByRole("button", { name: "Use the automatic goal" });
	const known = "Goal: Ever Grande City - Champion Wallace (automatic)";
	await expect(section.getByText(known)).toBeVisible();
	await expect(section.getByText("Out of logic")).toBeVisible();
	await expect(auto).toHaveCount(0);
	await expect(set).toBeDisabled();

	// Part of a name: refused, and kept while the page reloads its data.
	await goal.fill("Granite Cave");
	await expect(section.getByRole("status")).toContainText(
		"Choose a location from the list",
	);
	await expect(goal).toHaveAttribute("aria-invalid", "true");
	await tickAndReload(page);
	await tickAndReload(page);
	await expect(goal).toHaveValue("Granite Cave");
	await expect(goal).toBeFocused();
	await expect(set).toBeDisabled();
	await page.keyboard.press("Enter");
	expect(await calls(page, "set_slot_goal")).toEqual([]);
	expect(await calls(page, "get_hint_names")).toEqual([
		{ name: "Gravi_Emerald" },
	]);

	// An exact one, set with the button from the keyboard: focus isn't lost when it is disabled.
	await goal.pressSequentially(" - Item 1");
	await expect(section.getByRole("status")).toBeEmpty();
	await page.keyboard.press("Tab");
	await expect(set).toBeFocused();
	await page.keyboard.press("Enter");
	const picked = section.getByText("Goal: Granite Cave - Item 1 (your pick)");
	await expect(picked).toBeVisible();
	await expect(section.getByText("In logic", { exact: true })).toBeVisible();
	await expect(section.getByRole("status")).toHaveText("Goal saved.");
	await expect(goal).toHaveValue("");
	await expect(goal).toBeFocused();
	expect(await calls(page, "set_slot_goal")).toEqual([
		{ name: "Gravi_Emerald", location: "Granite Cave - Item 1" },
	]);

	await page.getByRole("link", { name: "Back to the room" }).click();
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await page.getByRole("tab", { name: "Details" }).click();
	await expect(picked).toBeVisible();
	await page.reload();
	await expect(picked).toBeVisible();
	await noHorizontalScroll(page);

	// The button goes away once used: focus moves to the input.
	await auto.focus();
	await page.keyboard.press("Enter");
	await expect(section.getByText(known)).toBeVisible();
	await expect(auto).toHaveCount(0);
	await expect(goal).toBeFocused();
	await expect(section.getByRole("status")).toHaveText("Goal saved.");
	expect(await calls(page, "set_slot_goal")).toEqual([
		{ name: "Gravi_Emerald", location: null },
	]);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await expect(
		section.getByText(
			"Objectif : Ever Grande City - Champion Wallace (automatique)",
		),
	).toBeVisible();
	const goalFr = section.getByLabel("Lieu de l'objectif");
	await goalFr.fill("Safari");
	await expect(section.getByRole("status")).toContainText(
		"Choisissez un lieu dans la liste",
	);
	await goalFr.fill("Safari Zone - Item 3");
	await page.keyboard.press("Enter");
	await expect(
		section.getByText("Objectif : Safari Zone - Item 3 (votre choix)"),
	).toBeVisible();
	await expect(section.getByRole("status")).toHaveText("Objectif enregistré.");
	await section
		.getByRole("button", { name: "Utiliser l'objectif automatique" })
		.click();
	await expect(section.getByText("(automatique)")).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("without a pack only the silence checkbox shows; with one, an unknown goal invites a pick", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/room/room-1/slot/Gravi_Zelda?view=details&mockRooms=1&mockActive=1",
	);
	const section = page.getByRole("region", { name: "Notifications" });
	const goal = section.getByLabel("Goal location");
	await expect(section.getByRole("checkbox")).toBeVisible();
	await expect(goal).toHaveCount(0);
	await expect(section.getByText(/goal/i)).toHaveCount(0);

	await page
		.getByLabel("Pack", { exact: true })
		.selectOption({ label: "Pokemon Platinum Archipelago" });
	await page.getByRole("button", { name: "Save" }).click();
	await expect(section.getByText(/^Goal unknown: choose/)).toBeVisible();
	await expect(section.getByText(/^The pack can't tell/)).toHaveCount(0);
	await goal.fill("Sanctuary");
	await page.keyboard.press("Enter");
	await expect(section.getByText("Goal: Sanctuary (your pick)")).toBeVisible();
	await expect(section.getByText(/^The pack can't tell/)).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a goal without a level yet: nothing about the pack while it loads, no raw Unknown in French", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto(`${EMERALD}&mockLogic=Loading`);
	const section = page.getByRole("region", { name: "Notifications" });
	await expect(section.getByText("(automatique)")).toBeVisible();
	await expect(section.getByText(/^Le pack ne peut pas dire/)).toHaveCount(0);

	// Before the slot first connects, Rust has no name for a picked goal and no names to list.
	await page.evaluate(() => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			const res = await invoke(cmd, ...rest);
			if (cmd === "get_hint_names") return { items: [], locations: [] };
			return cmd === "get_slot"
				? {
						...(res as object),
						goal: { location: "Unknown", picked: true, level: null },
					}
				: res;
		};
		return w.__mockTick();
	});
	await expect(section.getByText(/^Objectif : votre choix \(/)).toBeVisible();
	await expect(section.getByText("Unknown")).toHaveCount(0);
	await section.getByLabel("Lieu de l'objectif").fill("Safari Zone - Item 3");
	await expect(section.getByRole("status")).toContainText(
		"La liste des lieux n'est pas encore chargée",
	);
	await expect(
		section.getByRole("button", { name: "Définir l'objectif" }),
	).toBeDisabled();
	expect(errors).toEqual([]);
});

test("a failed silence or goal save shows an alert and restores the control, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockSetPrefsError=1`);
	const section = page.getByRole("region", { name: "Notifications" });
	const silence = section.getByRole("checkbox");
	await silence.click();
	await expect(section.getByRole("alert")).toHaveText(
		"Could not save the silence setting: mock: set_slot_muted failed",
	);
	await expect(silence).not.toBeChecked();

	const goal = section.getByLabel("Goal location");
	await goal.fill("Granite Cave - Item 1");
	await page.keyboard.press("Enter");
	await expect(section.getByRole("alert")).toHaveText(
		"Could not save the goal: mock: set_slot_goal failed",
	);
	await expect(goal).toHaveValue("Granite Cave - Item 1");
	await expect(section.getByRole("button", { name: "Set goal" })).toBeEnabled();
	await expect(section.getByText("(automatic)")).toBeVisible();
	await expect(section.getByRole("status")).toBeEmpty();

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await silence.click();
	await expect(section.getByRole("alert")).toHaveText(
		"Impossible d'enregistrer la mise en sourdine : mock: set_slot_muted failed",
	);
	await expect(silence).not.toBeChecked();
	await section.getByLabel("Lieu de l'objectif").fill("Granite Cave - Item 1");
	await page.keyboard.press("Enter");
	await expect(section.getByRole("alert")).toHaveText(
		"Impossible d'enregistrer l'objectif : mock: set_slot_goal failed",
	);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});
