import { expect, type Page, test } from "@playwright/test";

type Types = Record<string, boolean>;
type Invoke = (cmd: string, ...rest: unknown[]) => Promise<unknown>;
type MockWindow = {
	__mockIpcCalls: { cmd: string; args: { types: Types } }[];
	__TAURI_INTERNALS__: { invoke: Invoke };
	/** Saves held by `holdSaves`: what each one sent, and how to end it. */
	__saves: { types: Types; end: (ok: boolean) => void }[];
};

const ALL_ON = {
	unlocked: true,
	unstuck: true,
	hint: true,
	goal_achievable: true,
	goal_reached: true,
};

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
		// Only at first, so the language switch still works.
		if (!localStorage.getItem("PARAGLIDE_LOCALE"))
			localStorage.setItem("PARAGLIDE_LOCALE", l);
	}, locale);
}

async function noHorizontalScroll(page: Page) {
	expect(
		await page.evaluate(
			() =>
				document.documentElement.scrollWidth <= innerWidth &&
				[
					...document.querySelectorAll("[data-scroll-restoration-id=page]"),
				].every((el) => el.scrollWidth <= el.clientWidth),
		),
	).toBe(true);
}

/** What this page load saved. */
const saves = (page: Page) =>
	page.evaluate(() =>
		(window as unknown as MockWindow).__mockIpcCalls
			.filter((c) => c.cmd === "set_notify_types")
			.map((c) => c.args.types),
	);

/** Makes each save wait for `endSave`. */
const holdSaves = (page: Page) =>
	page.evaluate(() => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__saves = [];
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			if (cmd === "set_notify_types") {
				const { types } = rest[0] as { types: Types };
				const ok = await new Promise<boolean>((end) => {
					w.__saves.push({ types, end });
				});
				if (!ok) throw "disk full";
			}
			return invoke(cmd, ...rest);
		};
	});

/** Waits for save `n` (from 0) to be sent, ends it and returns what it sent. */
async function endSave(page: Page, n: number, ok: boolean) {
	await page.waitForFunction(
		(i) => (window as unknown as MockWindow).__saves.length > i,
		n,
	);
	return page.evaluate(
		([i, good]) => {
			const save = (window as unknown as MockWindow).__saves[i as number];
			save?.end(good as boolean);
			return save?.types;
		},
		[n, ok],
	);
}

const main = (page: Page) => page.getByRole("main");
/** The types are in Settings, a click away on every page. */
const openSettings = (page: Page) =>
	page.getByRole("navigation").getByRole("link", { name: "Settings" }).click();
const section = (page: Page) =>
	page.getByRole("region", { name: "Notifications" });
const types = (page: Page) =>
	page.getByRole("group", { name: /^(Notify me about|Me prévenir)/ });
const boxes = (page: Page) => types(page).getByRole("checkbox");
const box = (page: Page, name: string) =>
	main(page).getByRole("checkbox", { name, exact: true });

test("the types are on by default; a change is saved at once, survives a reload and shows on every page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await openSettings(page);
	await expect(boxes(page)).toHaveCount(5);
	for (const name of [
		"New checks in logic",
		"A game is no longer stuck",
		"New hints",
		"Your goal is in logic",
		"A player reached their goal",
	])
		await expect(box(page, name)).toBeChecked();
	await expect(
		main(page).getByText("To silence a single game, open its page."),
	).toBeVisible();
	await noHorizontalScroll(page);

	await box(page, "New checks in logic").focus();
	for (let i = 0; i < 2; i++) await page.keyboard.press("Tab");
	await expect(box(page, "New hints")).toBeFocused();
	await page.keyboard.press("Space");
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "New hints")).toBeFocused();
	expect(await saves(page)).toEqual([{ ...ALL_ON, hint: false }]);

	await page.reload();
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(
		types(page).getByRole("checkbox", { checked: true }),
	).toHaveCount(4);

	// From a slot's page too.
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(
		page.getByRole("button", { name: /^Items received/ }),
	).toBeVisible();
	await openSettings(page);
	await expect(box(page, "New hints")).not.toBeChecked();
	await noHorizontalScroll(page);

	await page
		.getByRole("combobox", { name: "Language" })
		.selectOption("Français");
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	for (const name of [
		"Nouvelles vérifications en logique",
		"Un jeu n'est plus bloqué",
		"Votre objectif est en logique",
		"Un joueur a atteint son objectif",
	])
		await expect(box(page, name)).toBeChecked();
	await expect(box(page, "Nouveaux indices")).not.toBeChecked();
	await expect(
		main(page).getByText(
			"Pour couper les notifications d'un seul jeu, ouvrez sa page.",
		),
	).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("works with no room configured", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await box(page, "Your goal is in logic").click();
	await expect(box(page, "Your goal is in logic")).not.toBeChecked();
	expect(await saves(page)).toEqual([{ ...ALL_ON, goal_achievable: false }]);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a failed save shows an alert and restores the checkbox, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings?mockRooms=1&mockSetPrefsError=1");
	await box(page, "New hints").click();
	await expect(section(page).getByRole("alert")).toHaveText(
		"Could not save the notification settings: mock: set_notify_types failed",
	);
	await expect(box(page, "New hints")).toBeChecked();

	await page
		.getByRole("combobox", { name: "Language" })
		.selectOption("Français");
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	await box(page, "Nouveaux indices").click();
	await expect(section(page).getByRole("alert")).toHaveText(
		"Impossible d'enregistrer les réglages des notifications : mock: set_notify_types failed",
	);
	await expect(box(page, "Nouveaux indices")).toBeChecked();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("two quick changes are both saved", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await expect(boxes(page)).toHaveCount(5);
	await holdSaves(page);
	await box(page, "New hints").click();
	await box(page, "Your goal is in logic").click();
	// Both show at once, before either is saved.
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "Your goal is in logic")).not.toBeChecked();

	expect(await endSave(page, 0, true)).toEqual({ ...ALL_ON, hint: false });
	expect(await endSave(page, 1, true)).toEqual({
		...ALL_ON,
		hint: false,
		goal_achievable: false,
	});
	await page.reload();
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "Your goal is in logic")).not.toBeChecked();
	expect(errors).toEqual([]);
});

test("a failed change isn't saved by the next one", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await expect(boxes(page)).toHaveCount(5);
	await holdSaves(page);
	await box(page, "New hints").click();
	await box(page, "Your goal is in logic").click();

	await endSave(page, 0, false);
	expect(await endSave(page, 1, true)).toEqual({
		...ALL_ON,
		goal_achievable: false,
	});
	await expect(box(page, "New hints")).toBeChecked();
	await expect(box(page, "Your goal is in logic")).not.toBeChecked();
	await expect(section(page).getByRole("alert")).toContainText("disk full");

	// One box clicked three times, the first save failing: it ends on the last click.
	const hints = box(page, "New hints");
	for (let i = 0; i < 3; i++) await hints.click();
	await endSave(page, 2, false);
	await endSave(page, 3, true);
	expect(await endSave(page, 4, true)).toEqual({
		...ALL_ON,
		hint: false,
		goal_achievable: false,
	});
	await expect.poll(async () => (await saves(page)).length).toBe(3);
	await expect(hints).not.toBeChecked();
	expect(errors).toEqual([]);
});

test("a failed load shows an alert and no checkbox, the rest of Settings works; coming back tries again", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings?mockGetPrefsError=1");
	await expect(section(page).getByRole("alert")).toHaveText(
		"Could not load the notification settings: mock: get_notify_types failed",
	);
	await expect(boxes(page)).toHaveCount(0);

	await page
		.getByRole("combobox", { name: "Language" })
		.selectOption("Français");
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	await expect(section(page).getByRole("alert")).toHaveText(
		"Impossible de charger les réglages des notifications : mock: get_notify_types failed",
	);
	await noHorizontalScroll(page);

	await page.evaluate((types) => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) =>
			cmd === "get_notify_types" ? types : invoke(cmd, ...rest);
	}, ALL_ON);
	await page.getByRole("navigation").getByRole("link").first().click();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText("Salons");
	await page.goBack();
	await expect(boxes(page)).toHaveCount(5);
	await expect(section(page).getByRole("alert")).toHaveCount(0);
	expect(errors).toEqual([]);
});

const bell = (page: Page) =>
	page.getByRole("banner").getByRole("button", { name: /^Notifications/ });
const panel = (page: Page) =>
	page.getByRole("dialog", { name: "Notifications" });

for (const [locale, inSettings, inPanel, help, failed] of [
	[
		"en",
		"System notifications",
		"Also show system notifications",
		"Also show them on your desktop, outside Amethyst.",
		"Could not save the notification settings",
	],
	[
		"fr",
		"Notifications système",
		"Afficher aussi les notifications système",
		"Les affiche aussi sur votre bureau, hors d'Amethyst.",
		"Impossible d'enregistrer les réglages des notifications ",
	],
] as const) {
	test(`system notifications: off at first, one switch in two places, ${locale}`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await useLocale(page, locale);
		await page.goto("/settings?mockRooms=1&mockActive=1&mockTicks=0");
		const setting = box(page, inSettings);
		const inCenter = panel(page).getByRole("checkbox", {
			name: inPanel,
			exact: true,
		});
		await expect(setting).not.toBeChecked();
		await expect(setting).toHaveAccessibleDescription(help);
		await setting.focus();
		await page.keyboard.press("Space");
		await expect(setting).toBeChecked();
		await noHorizontalScroll(page);

		// The history is empty: the switch shows all the same.
		await page.keyboard.press("Alt+n");
		await expect(inCenter).toBeChecked();
		await panel(page).getByText(inPanel).click();
		await expect(inCenter).not.toBeChecked();
		await expect(inCenter).toBeFocused();
		await page.keyboard.press("Escape");
		await expect(setting).toBeFocused();
		await expect(setting).not.toBeChecked();

		await setting.click();
		await expect(setting).toBeChecked();
		await page.reload();
		await expect(setting).toBeChecked();
		expect(errors).toEqual([]);
	});

	test(`a switch of the system notifications that can't be saved goes back and says why, ${locale}`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await useLocale(page, locale);
		await page.goto(
			"/settings?mockRooms=1&mockActive=1&mockTicks=0&mockSetPrefsError=1",
		);
		const text = `${failed}: mock: set_system_notes failed`;
		const setting = box(page, inSettings);
		await setting.click();
		await expect(section(page).getByRole("alert")).toHaveText(text);
		await expect(section(page).getByRole("alert")).toBeInViewport({ ratio: 1 });
		await expect(setting).not.toBeChecked();
		await noHorizontalScroll(page);

		await page.getByRole("navigation").getByRole("link").first().click();
		await expect(setting).toHaveCount(0);
		await bell(page).click();
		// Said once: not again in the next place.
		const inCenter = panel(page).getByRole("checkbox", { name: inPanel });
		await expect(inCenter).not.toBeChecked();
		await expect(panel(page).getByRole("alert")).toHaveCount(0);
		await inCenter.click();
		await expect(panel(page).getByRole("alert")).toHaveText(text);
		await expect(inCenter).not.toBeChecked();
		await expect(panel(page)).toBeInViewport({ ratio: 1 });
		expect(errors).toEqual([]);
	});
}

test("the system notifications' switch is in the panel with no room, and below a long history", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockTicks=0");
	const inCenter = panel(page).getByRole("checkbox", {
		name: "Also show system notifications",
	});
	await bell(page).click();
	await expect(inCenter).toBeInViewport({ ratio: 1 });
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockNotes=200");
	await bell(page).click();
	await expect(inCenter).toBeInViewport({ ratio: 1 });
});
