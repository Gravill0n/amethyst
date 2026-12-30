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
	// One page: no tabs, and neither a pack nor a goal to choose.
	for (const role of ["tab", "combobox", "textbox"] as const)
		await expect(page.getByRole("main").getByRole(role)).toHaveCount(0);
	await expect(list(page, /^Received items/).first()).toHaveText(
		/Acro Bike\s*×1/,
	);
	const missing = list(page, /^Missing locations/);
	await expect(missing.first()).toContainText("In logic");
	for (const label of ["Sequence break", "Inspect", "Out of logic"])
		await expect(missing.filter({ hasText: label }).first()).toBeVisible();
	await expect(page.getByText("No logic")).toHaveCount(0);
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

test("a pack that maps nothing shows No logic next to the pack line", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=NoPackLoaded");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	const line = page.getByText(/^Pack: Pokémon Emerald AP Tracker /);
	await expect(line).toBeVisible();
	await expect(line.getByText("No logic")).toBeVisible();
	for (const label of ["In logic", "Sequence break", "Inspect", "Out of logic"])
		await expect(
			page.getByRole("region", { name: /^Missing locations/ }).getByText(label),
		).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("without a ready logic the pack line says why, and no location has a level", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	for (const [logic, status] of [
		["Loading", "Loading…"],
		["Failed", "Pack error"],
	]) {
		await page.goto(
			`/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1&mockLogic=${logic}`,
		);
		await expect(
			page.getByText(/^Pack: Pokémon Emerald AP Tracker /).getByText(status),
		).toBeVisible();
		const missing = list(page, /^Missing locations/);
		await expect(missing.first()).toBeVisible();
		await expect(missing.filter({ hasText: /logic/ })).toHaveCount(0);
	}
	expect(errors).toEqual([]);
});

test("an old link to a tab opens the page", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	for (const view of ["details", "tracker"]) {
		await page.goto(
			`/room/room-1/slot/Gravi_Emerald?view=${view}&mockRooms=1&mockActive=1`,
		);
		await expect(
			page.getByRole("checkbox", { name: "Silence this slot" }),
		).toBeVisible();
		await expect(list(page, /^Received items/)).toHaveCount(4);
		await expect(list(page, /^Missing locations/).first()).toBeVisible();
	}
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

const EMERALD = "/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1";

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

	await page.getByRole("link", { name: "Back to the room" }).click();
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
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

test("a failed silence save shows an alert and restores the control, EN and FR", async ({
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

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await silence.click();
	await expect(section.getByRole("alert")).toHaveText(
		"Impossible d'enregistrer la mise en sourdine : mock: set_slot_muted failed",
	);
	await expect(silence).not.toBeChecked();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});
