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
const summary = (page: Page) =>
	main(page).locator("summary", { hasText: "Notifications" });
const boxes = (page: Page) => main(page).getByRole("checkbox");
const box = (page: Page, name: string) =>
	main(page).getByRole("checkbox", { name, exact: true });

/** The panel is inside the window, over the page: the element at its centre belongs to it. */
async function onTop(page: Page) {
	const panel = main(page).getByRole("group", {
		name: /^(Show a notification for|Afficher une notification pour)/,
	});
	const at = await panel.evaluate((el) => {
		const r = el.getBoundingClientRect();
		const hits = [0.1, 0.5, 0.9].flatMap((x) =>
			[0.1, 0.5, 0.9].map((y) =>
				document.elementFromPoint(r.x + r.width * x, r.y + r.height * y),
			),
		);
		return {
			inside: r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight,
			covered: hits.some((hit) => !el.parentElement?.contains(hit)),
		};
	});
	expect(at).toEqual({ inside: true, covered: false });
}

test("the types are on by default; a change is saved at once, survives a reload and shows on every page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await openSettings(page);
	const logic = page.getByRole("region", { name: "Logic" });
	await expect(logic).toBeVisible();
	// A font that arrives later changes the height of the text.
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	const before = await logic.boundingBox();
	await expect(boxes(page)).toHaveCount(0);

	await summary(page).focus();
	await page.keyboard.press("Enter");
	await expect(boxes(page)).toHaveCount(5);
	for (const name of [
		"New checks in logic",
		"Slot no longer stuck",
		"New hints",
		"Goal in logic",
		"Goal reached by any player",
	])
		await expect(box(page, name)).toBeChecked();
	await expect(
		main(page).getByText("To silence a single slot, open its page."),
	).toBeVisible();
	expect(await logic.boundingBox()).toEqual(before);
	await onTop(page);
	await noHorizontalScroll(page);

	// The checkboxes follow the summary in tab order.
	for (let i = 0; i < 3; i++) await page.keyboard.press("Tab");
	await expect(box(page, "New hints")).toBeFocused();
	await page.keyboard.press("Space");
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "New hints")).toBeFocused();
	expect(await saves(page)).toEqual([{ ...ALL_ON, hint: false }]);

	await page.reload();
	await summary(page).focus();
	await page.keyboard.press("Space");
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(main(page).getByRole("checkbox", { checked: true })).toHaveCount(
		4,
	);

	// From a slot's page too.
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(
		page.getByRole("heading", { name: "Items received" }),
	).toBeVisible();
	await openSettings(page);
	await summary(page).click();
	await expect(box(page, "New hints")).not.toBeChecked();
	await onTop(page);
	await noHorizontalScroll(page);

	await page.getByRole("button", { name: "FR" }).click();
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	await summary(page).click();
	for (const name of [
		"Nouvelles vérifications en logique",
		"Emplacement qui n'est plus bloqué",
		"Objectif en logique",
		"Objectif atteint par un joueur",
	])
		await expect(box(page, name)).toBeChecked();
	await expect(box(page, "Nouveaux indices")).not.toBeChecked();
	await expect(
		main(page).getByText(
			"Pour mettre un seul emplacement en sourdine, ouvrez sa page.",
		),
	).toBeVisible();
	await onTop(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("works with no room configured", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await summary(page).click();
	await box(page, "Goal in logic").click();
	await expect(box(page, "Goal in logic")).not.toBeChecked();
	expect(await saves(page)).toEqual([{ ...ALL_ON, goal_achievable: false }]);
	await onTop(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("Escape closes the panel and focuses the summary; a click outside closes it, one inside doesn't", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/settings");
	await summary(page).click();
	await box(page, "New hints").focus();
	await page.keyboard.press("Escape");
	await expect(boxes(page)).toHaveCount(0);
	await expect(summary(page)).toBeFocused();

	await page.keyboard.press("Enter");
	await main(page).getByText("To silence a single slot").click();
	await expect(boxes(page)).toHaveCount(5);
	await page.getByRole("heading", { name: "Settings" }).click();
	await expect(boxes(page)).toHaveCount(0);
});

test("a failed save shows an alert and restores the checkbox, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings?mockRooms=1&mockSetPrefsError=1");
	await summary(page).click();
	await box(page, "New hints").click();
	await expect(main(page).getByRole("alert")).toHaveText(
		"Could not save the notification settings: mock: set_notify_types failed",
	);
	await expect(box(page, "New hints")).toBeChecked();
	await onTop(page);

	await page.getByRole("button", { name: "FR" }).click();
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	await summary(page).click();
	await box(page, "Nouveaux indices").click();
	await expect(main(page).getByRole("alert")).toHaveText(
		"Impossible d'enregistrer les réglages des notifications : mock: set_notify_types failed",
	);
	await expect(box(page, "Nouveaux indices")).toBeChecked();
	await onTop(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("two quick changes are both saved", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await summary(page).click();
	await expect(boxes(page)).toHaveCount(5);
	await holdSaves(page);
	await box(page, "New hints").click();
	await box(page, "Goal in logic").click();
	// Both show at once, before either is saved.
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "Goal in logic")).not.toBeChecked();

	expect(await endSave(page, 0, true)).toEqual({ ...ALL_ON, hint: false });
	expect(await endSave(page, 1, true)).toEqual({
		...ALL_ON,
		hint: false,
		goal_achievable: false,
	});
	await page.reload();
	await summary(page).click();
	await expect(box(page, "New hints")).not.toBeChecked();
	await expect(box(page, "Goal in logic")).not.toBeChecked();
	expect(errors).toEqual([]);
});

test("a failed change isn't saved by the next one", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings");
	await summary(page).click();
	await expect(boxes(page)).toHaveCount(5);
	await holdSaves(page);
	await box(page, "New hints").click();
	await box(page, "Goal in logic").click();

	await endSave(page, 0, false);
	expect(await endSave(page, 1, true)).toEqual({
		...ALL_ON,
		goal_achievable: false,
	});
	await expect(box(page, "New hints")).toBeChecked();
	await expect(box(page, "Goal in logic")).not.toBeChecked();
	await expect(main(page).getByRole("alert")).toContainText("disk full");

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

test("a failed load shows an alert and no checkbox; reopening tries again", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/settings?mockGetPrefsError=1");
	await summary(page).click();
	await expect(main(page).getByRole("alert")).toHaveText(
		"Could not load the notification settings: mock: get_notify_types failed",
	);
	await expect(boxes(page)).toHaveCount(0);

	await page.getByRole("button", { name: "FR" }).click();
	await expect(page.locator("html")).toHaveAttribute("lang", "fr");
	await summary(page).click();
	await expect(main(page).getByRole("alert")).toHaveText(
		"Impossible de charger les réglages des notifications : mock: get_notify_types failed",
	);
	await noHorizontalScroll(page);

	await page.evaluate((types) => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) =>
			cmd === "get_notify_types" ? types : invoke(cmd, ...rest);
	}, ALL_ON);
	await summary(page).click();
	await summary(page).click();
	await expect(boxes(page)).toHaveCount(5);
	await expect(main(page).getByRole("alert")).toHaveCount(0);
	expect(errors).toEqual([]);
});
