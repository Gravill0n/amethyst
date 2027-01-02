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
			() =>
				document.documentElement.scrollWidth <= innerWidth &&
				[
					...document.querySelectorAll("[data-scroll-restoration-id=page]"),
				].every((el) => el.scrollWidth <= el.clientWidth),
		),
	).toBe(true);
}

const toOverview = (page: Page) =>
	page
		.getByRole("navigation")
		.getByRole("link", { name: /^(Room overview|Vue d'ensemble)/ });

function list(page: Page, heading: RegExp) {
	return page.getByRole("region", { name: heading }).getByRole("listitem");
}

test("your slots open their page, and others' get an alert", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	// Only your slots link to their page.
	await expect(
		page.getByRole("link", { name: "Ash", exact: true }),
	).toHaveCount(0);

	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" })
		.click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald$/);
	await expect(
		page.getByRole("heading", { name: "Gravi_Emerald", exact: true }),
	).toBeVisible();
	await expect(page.getByText("The goal isn't in logic yet")).toBeVisible();
	// No goal to choose.
	for (const role of ["tab", "combobox", "textbox"] as const)
		await expect(page.getByRole("main").getByRole(role)).toHaveCount(0);
	const checks = list(page, /^Checks$/);
	await expect(checks.first()).toContainText("In logic");
	await expect(checks.last()).toContainText("In logic");
	await show(page, "All left");
	await expect(checks.first()).toContainText("In logic");
	await expect(checks.last()).toContainText("Out of logic");
	await expect(page.getByText("No logic")).toHaveCount(0);
	await noHorizontalScroll(page);

	await toOverview(page).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);

	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Zelda" })
		.click();
	await expect(
		page.getByRole("heading", { name: "Gravi_Zelda", exact: true }),
	).toBeVisible();
	await expect(page.getByText("The goal is in logic")).toBeVisible();
	await expect(checks.getByText("In logic", { exact: true })).toHaveCount(3);
	await noHorizontalScroll(page);

	await page.goto("/room/room-1/slot/Ash");
	await expect(page.getByRole("alert")).toContainText("isn't one of yours");
	expect(errors).toEqual([]);
});

test("slot page in French", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" })
		.click();
	await expect(
		page.getByText("L'objectif n'est pas encore en logique"),
	).toBeVisible();
	await expect(
		page.getByRole("button", { name: "Objets reçus 7" }),
	).toBeVisible();
	const checks = list(page, /^Vérifications$/);
	await expect(checks.first()).toContainText("En logique");
	await show(page, "Restantes");
	await expect(checks.last()).toContainText("Hors logique");

	await page.goto("/room/room-1/slot/Gravi_Zelda");
	await expect(page.getByText("L'objectif est en logique")).toBeVisible();

	await page.goto(
		"/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1&mockLogic=no_tracker",
	);
	await expect(
		page.getByText("Aucune logique Universal Tracker est absent"),
	).toBeVisible();

	await page.goto("/room/room-1/slot/Ash");
	await expect(page.getByRole("alert")).toContainText("n'est pas à vous");
	expect(errors).toEqual([]);
});

test("without a ready logic the page says why, and no check has a mark", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	for (const [logic, status] of [
		["Loading", "Loading the logic…"],
		["no_apworld", "No logic This game's apworld isn't installed"],
	]) {
		await page.goto(
			`/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1&mockLogic=${logic}`,
		);
		await expect(page.getByText(status)).toBeVisible();
		await expect(page.getByText(/^The goal/)).toHaveCount(0);
		const checks = list(page, /^Checks$/);
		await expect(checks.first()).toBeVisible();
		await expect(checks.filter({ hasText: /logic/ })).toHaveCount(0);
		await noHorizontalScroll(page);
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
		await expect(muteButton(page)).toBeVisible();
		await expect(list(page, /^Checks$/).first()).toBeVisible();
	}
	expect(errors).toEqual([]);
});

/** One of the page's sections: its button, whose name ends with a count. */
const tab = (page: Page, name: string) =>
	page
		.getByRole("navigation", { name: "Sections" })
		.getByRole("button", { name: new RegExp(`^${name}( \\d+)?$`) });

/** By its name only, or also by its state. */
const muteButton = (page: Page, pressed?: boolean) =>
	page.getByRole("button", {
		name: /^(Silence|Couper les) notifications$/,
		pressed,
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
/** Nothing changes but on `tick`. */
const QUIET = `${EMERALD}&mockTicks=0`;

function calls(page: Page, cmd: string) {
	return page.evaluate(
		(c) =>
			(window as unknown as MockWindow).__mockIpcCalls
				.filter((x) => x.cmd === c)
				.map((x) => x.args),
		cmd,
	);
}

const checksSection = (page: Page) =>
	page.getByRole("region", { name: /^(Checks|Vérifications)$/ });

const viewButton = (page: Page, name: string) =>
	checksSection(page)
		.getByRole("group", { name: /^(Checks shown|Vérifications affichées)$/ })
		.getByRole("button", { name, exact: true });
/** Switches to one of the three views. */
const show = (page: Page, name: string) => viewButton(page, name).click();

/** A region of the checks by its exact name. */
const region = (page: Page, name: string) =>
	checksSection(page).getByRole("group", { name, exact: true });

const tick = (page: Page) =>
	page.evaluate(() => (window as unknown as MockWindow).__mockTick());

/** The checks in logic, added up from the bars of the regions shown. */
async function inLogicTotal(page: Page) {
	const bars = await checksSection(page)
		.locator("summary [role=img]")
		.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label") ?? ""));
	return bars.reduce((n, t) => n + Number(/(\d+) in logic/.exec(t)?.[1]), 0);
}

/** Holds the next answer of `cmd`, already made; call the result to let it go and the page draw it. */
async function holdNext(page: Page, cmd: string) {
	const letGo = await page.evaluateHandle((held) => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		let done = () => {};
		const released = new Promise<void>((r) => {
			done = r;
		});
		let next = true;
		w.__TAURI_INTERNALS__.invoke = async (c, ...rest) => {
			const answer = invoke(c, ...rest);
			if (c === held && next) {
				next = false;
				answer.catch(() => {});
				await released;
			}
			return answer;
		};
		return async () => {
			done();
			for (let i = 0; i < 2; i++) await new Promise(requestAnimationFrame);
		};
	}, cmd);
	return () => letGo.evaluate((f) => f());
}

/** One overview event, and the page drawn with the data it reloaded (one more check in logic). */
async function tickAndReload(page: Page) {
	await expect(checksSection(page).locator("summary").first()).toBeVisible();
	const before = await inLogicTotal(page);
	await page.evaluate(() => (window as unknown as MockWindow).__mockTick());
	await expect.poll(() => inLogicTotal(page)).toBeGreaterThan(before);
}

test("checks are grouped by region, with counts and rows only when open", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	// A tick gets one of Gravi_Zelda's checks done.
	await page.goto(
		"/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1&mockTicks=0",
	);
	const checks = checksSection(page);
	const names = checks.getByRole("heading", { level: 3 });
	// Only the regions with something in logic.
	await expect(viewButton(page, "In logic")).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(names).toHaveText(["Granite Cave"]);
	await expect(region(page, "Granite Cave")).toContainText("3 in logic");
	await expect(checks.locator("li")).toHaveCount(3);

	await show(page, "All left");
	await expect(names).toHaveText([
		"Granite Cave",
		"Meteor Falls",
		"Mt. Chimney",
		"Petalburg Woods",
		"Route 104",
		"Route 110",
		"Rusturf Tunnel",
		"Safari Zone",
		"Other checks",
	]);
	const bar = (name: string) => region(page, name).getByRole("img");
	await expect(region(page, "Granite Cave")).toContainText("3 left");
	await expect(bar("Granite Cave")).toHaveAccessibleName(
		"3 done, 3 in logic, 6 in total",
	);
	await expect(region(page, "Safari Zone")).toContainText("2 left");
	await expect(bar("Safari Zone")).toHaveAccessibleName(/ 0 in logic/);
	await expect(region(page, "Other checks")).toContainText("1 left");
	expect(await inLogicTotal(page)).toBe(3);

	// Only the region with checks in logic starts open; closed ones have no rows in the page.
	await expect(checks.locator("li")).toHaveCount(3);
	const safari = region(page, "Safari Zone");
	await safari.getByRole("heading").click();
	await expect(safari.getByRole("listitem")).toHaveCount(2);
	await safari.locator("summary").focus();
	await page.keyboard.press("Enter");
	await expect(safari.locator("li")).toHaveCount(0);
	await page.keyboard.press("Space");
	await expect(safari.getByRole("listitem")).toHaveCount(2);
	await expect(safari.locator("summary")).toBeFocused();

	await show(page, "Done");
	await expect(region(page, "Granite Cave")).toContainText("3 done");
	await expect(region(page, "Granite Cave").locator("li")).toHaveText([
		"Granite Cave - Hidden Item 1",
		"Granite Cave - Hidden Item 2",
		"Granite Cave - Hidden Item 3",
	]);
	await expect(region(page, "Safari Zone")).toHaveCount(0);
	expect(await inLogicTotal(page)).toBe(3);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("the filter and the open regions survive an update", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const checks = checksSection(page);
	const filter = checks.getByRole("searchbox", { name: "Filter checks" });
	await show(page, "All left");
	const status = checks.getByRole("status");
	await expect(status).toBeEmpty();
	await region(page, "Granite Cave").getByRole("heading").click();
	await region(page, "Safari Zone").getByRole("heading").click();

	// A region's name keeps its checks; its count stays the whole region's.
	await filter.fill("ROUTE");
	await expect(status).toHaveText("Results: 6 of 24");
	await expect(checks.getByRole("heading", { level: 3 })).toHaveText([
		"Route 104",
		"Route 110",
	]);
	await expect(checks.getByRole("listitem")).toHaveCount(6);
	await region(page, "Route 110").getByRole("heading").click();
	await expect(checks.locator("li")).toHaveCount(3);

	await filter.focus();
	// Enough updates to bring Route 104 into logic.
	await page.evaluate(async () => {
		for (let i = 0; i < 8; i++)
			await (window as unknown as MockWindow).__mockTick();
	});
	await expect(region(page, "Route 104").getByRole("img")).toHaveAccessibleName(
		/ [1-3] in logic/,
	);
	await expect(filter).toBeFocused();
	await expect(filter).toHaveValue("ROUTE");
	await expect(checks.locator("li")).toHaveCount(3);

	// Part of a check's name.
	await filter.fill("route 104 - item 2");
	await expect(status).toHaveText("Results: 1 of 24");
	await expect(checks.getByRole("listitem")).toHaveCount(1);
	await expect(region(page, "Route 104")).toContainText("3 left");

	await filter.fill("zzz");
	await expect(status).toHaveText("No check in this view matches the filter");
	await expect(checks.locator("li")).toHaveCount(0);

	// Cleared: what you opened and closed before is back, also after another update.
	await filter.clear();
	await tickAndReload(page);
	await expect(status).toBeEmpty();
	await expect(region(page, "Granite Cave").locator("li")).toHaveCount(0);
	await expect(region(page, "Safari Zone").locator("li")).toHaveCount(2);
	await expect(region(page, "Route 104").locator("li")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("a new check in logic raises its region's count without opening it", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(QUIET);
	await show(page, "All left");
	const chimney = region(page, "Mt. Chimney");
	const bar = chimney.getByRole("img");
	await expect(bar).toHaveAccessibleName("0 done, 0 in logic, 3 in total");
	await tickAndReload(page);
	await tickAndReload(page);
	await expect(bar).toHaveAccessibleName("0 done, 1 in logic, 3 in total");
	await expect(chimney.locator("li")).toHaveCount(0);
});

/** Opens the slot without ticks, and waits for the read that follows the loader's. */
async function openQuiet(page: Page, params = "") {
	await page.goto(`${QUIET}${params}`);
	await expect(checksSection(page)).toBeVisible();
	await expect.poll(async () => (await calls(page, "get_slot")).length).toBe(2);
}

const goTo = (page: Page, slot: string) =>
	page.evaluate(
		(s) => history.pushState(null, "", `/room/room-1/slot/${s}`),
		slot,
	);

test("what changes while the page opens is shown without another event", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/room/room-1?mockRooms=1&mockActive=1&mockTicks=0");
	const link = page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" });
	await expect(link).toBeVisible();
	const letGo = await holdNext(page, "get_slot");
	await link.click();
	await expect.poll(async () => (await calls(page, "get_slot")).length).toBe(1);
	await tick(page);
	await letGo();
	await expect.poll(() => inLogicTotal(page)).toBe(6);
});

test("a late answer replaces no newer one, nor another slot's", async ({
	page,
}) => {
	await useLocale(page, "en");
	await openQuiet(page);
	expect(await inLogicTotal(page)).toBe(5);
	const older = await holdNext(page, "get_slot");
	await tick(page);
	await tick(page);
	await expect.poll(() => inLogicTotal(page)).toBe(7);
	await older();
	expect(await inLogicTotal(page)).toBe(7);

	await goTo(page, "Gravi_Zelda");
	await expect(
		page.getByRole("heading", { name: "Gravi_Zelda", exact: true }),
	).toBeVisible();
	const zelda = await holdNext(page, "get_slot");
	await tick(page);
	await goTo(page, "Gravi_Emerald");
	await expect.poll(() => inLogicTotal(page)).toBe(8);
	await tick(page);
	await expect.poll(() => inLogicTotal(page)).toBe(9);
	await zelda();
	expect(await inLogicTotal(page)).toBe(9);
});

test("a failed read and another room's event change nothing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await openQuiet(page);
	expect(await inLogicTotal(page)).toBe(5);
	await page.evaluate(() => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			const answer = await invoke(cmd, ...rest);
			if (cmd !== "get_slot") return answer;
			w.__TAURI_INTERNALS__.invoke = invoke;
			throw "no answer";
		};
	});
	const reads = async () => (await calls(page, "get_slot")).length;
	const before = await reads();
	await tick(page);
	await expect.poll(reads).toBe(before + 1);
	expect(await inLogicTotal(page)).toBe(5);

	await page.evaluate(async () => {
		const { invoke } = (window as unknown as MockWindow).__TAURI_INTERNALS__;
		const o = (await invoke("get_overview")) as object;
		const payload = { ...o, room_id: "room-2" };
		await invoke("plugin:event|emit", { event: "overview", payload });
	});
	expect(await reads()).toBe(before + 1);
	await tick(page);
	await expect.poll(() => inLogicTotal(page)).toBe(7);
	expect(errors).toEqual([]);
});

test("an update keeps the scroll position", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockRegions=700`);
	await show(page, "All left");
	await region(page, "Region 300").getByRole("heading").click();
	const scrollTop = () =>
		page.evaluate(
			() =>
				document.querySelector("[data-scroll-restoration-id=page]")?.scrollTop,
		);
	const top = await scrollTop();
	expect(top).toBeGreaterThan(1000);
	await tickAndReload(page);
	await tickAndReload(page);
	expect(await scrollTop()).toBe(top);
	await expect(region(page, "Region 300").locator("li")).toHaveCount(4);
});

test("without a logic the list is flat and the filter works", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockLogic=no_apworld`);
	const checks = checksSection(page);
	await expect(checks.getByRole("listitem")).toHaveCount(24);
	await expect(checks.getByRole("heading", { level: 3 })).toHaveCount(0);
	await checks.getByRole("searchbox").fill("cave");
	await expect(checks.getByRole("listitem")).toHaveCount(3);
	await expect(checks.getByRole("status")).toHaveText("Results: 3 of 24");
	await checks.getByRole("searchbox").fill("zzz");
	await expect(checks.getByRole("status")).toHaveText(
		"No check in this view matches the filter",
	);
	expect(errors).toEqual([]);
});

test("700 regions: closed ones have no rows, and long names fit, in French", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto(
		"/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1&mockRegions=700&mockTicks=0",
	);
	const checks = checksSection(page);
	await show(page, "Restantes");
	await expect(checks.getByRole("heading", { level: 3 })).toHaveCount(700);
	await expect(checks.locator("li")).toHaveCount(5);
	await expect(region(page, "Region 700")).toContainText("4 restantes");
	await noHorizontalScroll(page);
	await checks
		.getByRole("searchbox", { name: "Filtrer les vérifications" })
		.fill("region 700");
	await expect(checks.getByRole("status")).toHaveText("Résultats : 4 sur 2860");
	await expect(checks.getByRole("listitem")).toHaveCount(4);
	await checks.getByRole("searchbox").fill("zzz");
	await expect(checks.getByRole("status")).toHaveText(
		"Aucune vérification de cette vue ne correspond au filtre",
	);

	await page.goto(
		"/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1&mockTicks=0",
	);
	await show(page, "Restantes");
	await expect(region(page, "Autres vérifications")).toContainText(
		"1 restante",
	);
	expect(errors).toEqual([]);
});

test("silence a slot: kept after leaving the page and after a reload, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const silence = muteButton(page);
	await expect(silence).toHaveAttribute("aria-pressed", "false");
	await silence.focus();
	await page.keyboard.press("Space");
	await expect(silence).toHaveAttribute("aria-pressed", "true");
	await expect(silence).toBeFocused();
	expect(await calls(page, "set_slot_muted")).toEqual([
		{ name: "Gravi_Emerald", muted: true },
	]);

	await toOverview(page).click();
	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" })
		.click();
	await expect(silence).toHaveAttribute("aria-pressed", "true");

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await expect(silence).toHaveAttribute("aria-pressed", "true");
	await silence.click();
	await expect(silence).toHaveAttribute("aria-pressed", "false");
	await page.reload();
	await expect(silence).toHaveAttribute("aria-pressed", "false");
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("the mute button doesn't flicker back when the page reloads during the save", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(EMERALD);
	const silence = muteButton(page);
	await expect(silence).toHaveAttribute("aria-pressed", "false");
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
	expect(await silence.getAttribute("aria-pressed")).toBe("true");
	await page.evaluate(() => (window as unknown as MockWindow).__finishSave());
	await expect
		.poll(async () => (await calls(page, "set_slot_muted")).length)
		.toBe(1);
	await tickAndReload(page);
	expect(await silence.getAttribute("aria-pressed")).toBe("true");
});

test("a failed silence save shows an alert and restores the control, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockSetPrefsError=1`);
	const silence = muteButton(page);
	await silence.click();
	await expect(page.getByRole("main").getByRole("alert")).toHaveText(
		"Could not save the silence setting: mock: set_slot_muted failed",
	);
	await expect(silence).toHaveAttribute("aria-pressed", "false");

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await silence.click();
	await expect(page.getByRole("main").getByRole("alert")).toHaveText(
		"Impossible de couper ou de rétablir les notifications : mock: set_slot_muted failed",
	);
	await expect(silence).toHaveAttribute("aria-pressed", "false");
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

const logicSection = (page: Page) =>
	page.getByRole("region", { name: /^(Logic|Logique)$/ });
const logicStatus = (page: Page) =>
	logicSection(page).getByRole("status", { name: /^(Logic|Logique)$/ });

const SETTINGS = "Open the settings";
const CHOOSE = "Choose the YAML";
const FRENCH: Record<string, string> = {
	[SETTINGS]: "Ouvrir les réglages",
	[CHOOSE]: "Choisir le YAML",
	Retry: "Réessayer",
};
/** Each reason, its detail if any, part of its texts in English and French, and its actions. */
const REASONS: [string, string, RegExp, RegExp, string[]][] = [
	["no_archipelago", "", /Install it/, /Installez-le/, [SETTINGS]],
	["not_set_up", "", /Set it up/, /Configurez-le/, [SETTINGS]],
	["no_tracker", "", /say where to put/, /où le placer/, [SETTINGS]],
	["no_start", "", /couldn't start/, /pu démarrer/, [SETTINGS, "Retry"]],
	["timeout", "", /set aside/, /mis de côté/, ["Retry"]],
	["stopped", "", /all your slots/, /tous vos emplac/, ["Retry"]],
	["no_apworld", "", /then retry/, /puis réessayez/, ["Retry"]],
	["generator", "", /Another version/, /Une version/, ["Retry"]],
	["crash", "", /had an error/, /une erreur/, ["Retry"]],
	["disabled", "", /The author/, /L'auteur/, []],
	["needs_yaml", "", /put it there/, /placez-le/, [CHOOSE, "Retry"]],
	["needs_yaml", "several", /leave only/, /ne laissez/, [CHOOSE, "Retry"]],
	["bad_yaml", "wrong_name", /No player/, /Aucun joueur/, [CHOOSE]],
	["bad_yaml", "wrong_game", /another game/, /un autre jeu/, [CHOOSE]],
	["bad_yaml", "unreadable", /can't be read/, /être lu comme/, [CHOOSE]],
	["bad_yaml", "too_large", /over 1 MiB/, /dépasse 1 Mio/, [CHOOSE]],
	["bad_yaml", "several", /Several diff/, /Plusieurs joueurs/, [CHOOSE]],
	["bad_yaml", "not_saved", /couldn't save/, /pu enregistrer/, [CHOOSE]],
];

for (const locale of ["en", "fr"] as const)
	test(`each reason says what to do, ${locale}`, async ({ page }) => {
		const errors = trackErrors(page);
		await useLocale(page, locale);
		for (const [why, detail, en, fr, actions] of REASONS) {
			await page.goto(`${EMERALD}&mockLogic=${why}&mockDetail=${detail}`);
			const status = logicStatus(page);
			await expect(status).toContainText(locale === "en" ? en : fr);
			await expect(status).toContainText(
				locale === "en" ? "No logic" : "Aucune logique",
			);
			const buttons = logicSection(page).locator("a, button");
			await expect(buttons).toHaveText(
				locale === "en" ? actions : actions.map((a) => FRENCH[a]),
			);
			// A code is translated, not shown.
			await expect(logicSection(page).locator("details")).toHaveCount(0);
			await expect(checksSection(page).getByRole("listitem")).toHaveCount(24);
			await noHorizontalScroll(page);
		}
		expect(errors).toEqual([]);
	});

test("Retry loads the logic at once, once, without a restart, and keeps the focus", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockLogic=stopped`);
	const status = logicStatus(page);
	await expect(status).toContainText("Logic stopped after too many failures");
	const runner = () =>
		page.evaluate(async () => {
			const w = window as unknown as MockWindow;
			const o = await w.__TAURI_INTERNALS__.invoke("get_overview");
			return (o as { runner: number }).runner;
		});
	const before = await runner();
	const retry = page.getByRole("button", { name: "Retry" });
	await retry.focus();
	await page.keyboard.press("Enter");
	await page.keyboard.press("Enter");
	await expect(status).toHaveText("Loading the logic…");
	await expect(retry).toHaveCount(0);
	await expect(logicSection(page)).toBeFocused();
	await tick(page);
	await expect(status).toHaveText("The goal isn't in logic yet");
	await expect(logicSection(page)).toBeFocused();
	await expect(region(page, "Granite Cave")).toContainText("3 in logic");
	expect(await calls(page, "retry_logic")).toHaveLength(1);
	expect(await runner()).toBe(before);
	expect(errors).toEqual([]);
});

test("a retry that ends the same shows the reason again; one that can't be sent says so", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockLogic=timeout&mockRetry=fail`);
	const status = logicStatus(page);
	const retry = page.getByRole("button", { name: "Retry" });
	await retry.click();
	await expect(status).toHaveText("Loading the logic…");
	await tick(page);
	await expect(status).toContainText("This slot's logic took too long");

	await page.evaluate(() => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			if (cmd === "retry_logic") throw "no answer";
			return invoke(cmd, ...rest);
		};
	});
	await retry.click();
	await expect(logicSection(page).getByRole("alert")).toHaveText(
		"Something went wrong. Try again.",
	);
	await expect(status).toContainText("This slot's logic took too long");
	await expect(retry).toBeVisible();
});

test("what is read before Retry or a new YAML is through doesn't count", async ({
	page,
}) => {
	await useLocale(page, "en");
	await openQuiet(page, "&mockLogic=crash&mockRetry=fail");
	const status = logicStatus(page);
	const failed = "The logic failed on this slot";
	await expect(status).toContainText(failed);
	const before = await holdNext(page, "get_slot");
	await tick(page);
	const retried = await holdNext(page, "retry_logic");
	await page.getByRole("button", { name: "Retry" }).click();
	await expect(status).toHaveText("Loading the logic…");
	await before();
	expect(await status.textContent()).toBe("Loading the logic…");
	// The same reason again, but the page can't know yet that it is a new one.
	const during = await holdNext(page, "get_slot");
	await tick(page);
	await during();
	expect(await status.textContent()).toBe("Loading the logic…");
	await retried();
	await expect(status).toContainText(failed);

	await openQuiet(page, "&mockYamlOptions=1&mockYaml=ok");
	const chosen = await holdNext(page, "choose_slot_yaml");
	await page.getByRole("button", { name: "Choose another YAML" }).click();
	const older = await holdNext(page, "get_slot");
	await tick(page);
	await chosen();
	await expect.poll(() => inLogicTotal(page)).toBe(6);
	await older();
	expect(await inLogicTotal(page)).toBe(6);
});

test("a reason stays silent while it doesn't change, and nothing else is blocked", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockLogic=crash&mockDetail=boom`);
	const status = logicStatus(page);
	await expect(status).toContainText("The logic failed on this slot");
	const details = logicSection(page).locator("details");
	await details.locator("summary").click();
	const node = await status.elementHandle();
	await page.evaluate((el) => {
		const w = window as unknown as { changes: number };
		w.changes = 0;
		new MutationObserver((list) => {
			w.changes += list.length;
		}).observe(el as Node, {
			childList: true,
			characterData: true,
			subtree: true,
		});
	}, node);
	const reads = (await calls(page, "get_slot")).length;
	await tick(page);
	await tick(page);
	await expect
		.poll(async () => (await calls(page, "get_slot")).length)
		.toBeGreaterThan(reads + 1);
	expect(
		await page.evaluate(
			() => (window as unknown as { changes: number }).changes,
		),
	).toBe(0);
	await expect(details.getByText("boom")).toBeVisible();
	await muteButton(page).click();
	await expect(muteButton(page, true)).toBeVisible();
	await tab(page, "Items received").click();
	await expect(page.getByText("Stone Badge")).toBeVisible();
});

test("the detail is plain text, apart from the reason, and fits", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	const detail = `Traceback:\n  <img src=x onerror=alert(1)> <b>bold</b>\n${"x".repeat(900)}`;
	await page.goto(
		`${EMERALD}&mockLogic=generator&mockDetail=${encodeURIComponent(detail)}`,
	);
	await expect(logicStatus(page)).toContainText("couldn't be rebuilt");
	await expect(logicStatus(page)).not.toContainText("Traceback");
	const section = logicSection(page);
	await expect(section.getByText("Traceback")).toBeHidden();
	await section.getByText("Technical details").click();
	expect(await section.locator("pre").textContent()).toBe(detail);
	await expect(section.locator("img, b")).toHaveCount(0);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("setting logic up in Settings gives the open room its logic", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockLogic=not_set_up`);
	await page.getByRole("link", { name: SETTINGS }).click();
	await expect(page).toHaveURL(/\/settings$/);
	await page.getByRole("button", { name: "Set up" }).click();
	await expect(page.getByRole("status")).toHaveText("Logic is ready.");
	await page.getByRole("banner").getByLabel("Back").click();
	await expect(page).toHaveURL(/\/slot\/Gravi_Emerald/);
	await tick(page);
	await expect(logicStatus(page)).toHaveText("The goal isn't in logic yet");
	await expect(logicSection(page).locator("a, button")).toHaveCount(0);

	// Universal Tracker is installed by hand, then "Check again" finds it.
	await page.goto(`${EMERALD}&mockLogic=no_tracker`);
	await page.getByRole("link", { name: SETTINGS }).click();
	await expect(page.getByRole("status")).toContainText("is missing");
	await page.evaluate(() =>
		(
			window as unknown as { __mockInstallTracker: () => void }
		).__mockInstallTracker(),
	);
	await page.getByRole("button", { name: "Check again" }).click();
	await expect(page.getByRole("status")).toHaveText("Logic is ready.");
	await page.getByRole("banner").getByLabel("Back").click();
	await tick(page);
	await expect(logicStatus(page)).toHaveText("The goal isn't in logic yet");
	expect(errors).toEqual([]);
});

test("a done goal isn't said to be out of logic, and options from a YAML have a note, EN and FR", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(`${EMERALD}&mockGoalDone=1&mockYamlOptions=1`);
	await expect(logicStatus(page)).toHaveText("The goal is done");
	await expect(logicSection(page)).toContainText(
		"This game doesn't give Amethyst its options",
	);
	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await expect(logicStatus(page)).toHaveText("L'objectif est atteint");
	await expect(logicSection(page)).toContainText(
		"Ce jeu ne donne pas ses options",
	);
	await page.goto("/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1");
	await expect(logicStatus(page)).toHaveText("L'objectif est en logique");
	await expect(logicSection(page)).not.toContainText("options");
});

test("choosing the YAML: refused, then taken, then another one, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockLogic=needs_yaml`);
	const section = logicSection(page);
	const status = logicStatus(page);
	const alert = section.getByRole("alert");
	const choose = section.getByRole("button", { name: CHOOSE });
	await expect(status).toContainText("This slot's YAML is needed");
	const reason = await status.textContent();

	// Nothing else happens while the dialog is open.
	const closeDialog = await holdNext(page, "choose_slot_yaml");
	await choose.focus();
	await page.keyboard.press("Enter");
	await expect(choose).toHaveAttribute("aria-disabled", "true");
	await page.keyboard.press("Enter");
	const retry = section.getByRole("button", { name: "Retry" });
	await expect(retry).toHaveAttribute("aria-disabled", "true");
	await retry.dispatchEvent("click");
	expect(await calls(page, "retry_logic")).toHaveLength(0);
	await expect(status).toHaveText(reason ?? "");
	await closeDialog();
	await expect(alert).toHaveText(
		"This file has this slot's name, but for another game. Nothing has changed.",
	);
	await expect(status).toHaveText(reason ?? "");
	await expect(choose).toBeFocused();
	await expect(choose).toHaveAttribute("aria-disabled", "false");
	await noHorizontalScroll(page);
	// The page sends the slot's name, never a path.
	expect(await calls(page, "choose_slot_yaml")).toEqual([
		{ name: "Gravi_Emerald" },
	]);

	await page.keyboard.press("Enter");
	await expect(status).toHaveText("Loading the logic…");
	await expect(section).toBeFocused();
	await expect(alert).toHaveCount(0);
	await tick(page);
	const taken = "Amethyst now uses its own copy of the file you chose.";
	await expect(status).toHaveText(`The goal isn't in logic yet${taken}`);
	await expect(region(page, "Granite Cave")).toContainText("3 in logic");
	await expect(section).toContainText("they come from this slot's YAML");

	// With logic: it stays, and so does the focus.
	const another = section.getByRole("button", { name: "Choose another YAML" });
	await expect(section.locator("a, button")).toHaveCount(1);
	await another.focus();
	await page.keyboard.press("Enter");
	await expect
		.poll(async () => (await calls(page, "choose_slot_yaml")).length)
		.toBe(3);
	await tick(page);
	await expect(status).toHaveText(`The goal isn't in logic yet${taken}`);
	await expect(another).toBeFocused();
	await noHorizontalScroll(page);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await section.getByRole("button", { name: "Choisir un autre YAML" }).click();
	await expect(status).toContainText(
		"Amethyst utilise maintenant sa propre copie du fichier choisi.",
	);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a YAML that can't be used says why and changes nothing; a cancelled dialog says nothing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	const refused = {
		wrong_name: /^No player in this file.* Nothing has changed\.$/,
		unreadable: /^This file can't be read as a YAML\. Nothing/,
		too_large: /^This file is over 1 MiB/,
		several: /^Several different players/,
		not_saved: /^Amethyst couldn't save its copy/,
		something_new: /^It must be the YAML this slot was made with\. Nothing/,
		gone: /^Something went wrong\. Try again\.$/,
	};
	await useLocale(page, "en");
	await page.goto(
		`${EMERALD}&mockYamlOptions=1&mockYaml=${Object.keys(refused)},cancel`,
	);
	const section = logicSection(page);
	const button = section.getByRole("button", { name: "Choose another YAML" });
	for (const text of Object.values(refused)) {
		await button.click();
		await expect(section.getByRole("alert")).toHaveText(text);
		await expect(logicStatus(page)).toHaveText("The goal isn't in logic yet");
		await expect(button).toBeFocused();
	}
	await button.click();
	await expect(section.getByRole("alert")).toHaveCount(0);
	await expect(logicStatus(page)).toHaveText("The goal isn't in logic yet");
	expect(await calls(page, "choose_slot_yaml")).toHaveLength(8);
	expect(errors).toEqual([]);
});

test("another YAML is offered only where it can change the logic", async ({
	page,
}) => {
	await useLocale(page, "en");
	const button = page.getByRole("button", { name: /YAML/ });
	for (const [why, offered] of [
		["generator", 1],
		["crash", 1],
		["timeout", 1],
		["no_apworld", 0],
		["stopped", 0],
	] as const) {
		await page.goto(`${EMERALD}&mockYamlOptions=1&mockLogic=${why}`);
		await expect(logicStatus(page)).toContainText("No logic");
		await expect(button).toHaveCount(offered);
	}
	for (const url of [EMERALD, `${EMERALD}&mockLogic=generator`]) {
		await page.goto(url);
		await expect(checksSection(page)).toBeVisible();
		await expect(button).toHaveCount(0);
	}
});

/** What the header says of the checks, in one line. */
const legend = (page: Page) =>
	page.getByRole("main").getByRole("list").first().getByRole("listitem");

test("the header counts the checks like the sidebar, with and without logic, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	const zelda = "/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1";
	await page.goto(`${zelda}&mockTicks=0`);
	await expect(legend(page)).toHaveText([
		"7 done",
		"3 in logic",
		"21 out of logic",
	]);
	await expect(
		page.getByRole("navigation").getByRole("link", { name: /^Gravi_Zelda/ }),
	).toHaveAccessibleName(/7 done, 3 in logic, 31 in total$/);
	// Its bars, in the sidebar and on this page, then on the overview: as wide as the numbers say.
	const bars = page.locator(
		'[role=img][aria-label="7 done, 3 in logic, 31 in total"]',
	);
	const parts = () =>
		bars.evaluateAll((all) =>
			all.map((bar) =>
				[".bg-done", ".bg-ok"].map((part) => {
					const el = bar.querySelector(part);
					const width = (e: Element) =>
						Number.parseFloat(getComputedStyle(e).width);
					return el && (width(el) / width(bar)).toFixed(2);
				}),
			),
		);
	const drawn = [(7 / 31).toFixed(2), (3 / 31).toFixed(2)];
	expect(await parts()).toEqual([drawn, drawn]);
	await page.keyboard.press("Alt+0");
	await expect(page.getByRole("table")).toHaveCount(2);
	expect(await parts()).toEqual([drawn, drawn]);
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(legend(page)).toHaveCount(3);
	await tick(page);
	await expect(legend(page)).toHaveText([
		"8 done",
		"3 in logic",
		"20 out of logic",
	]);
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		"Gravi_Zelda",
	);

	for (const logic of ["stopped", "Loading"]) {
		await page.goto(`${QUIET}&mockLogic=${logic}`);
		await expect(legend(page)).toHaveText(["0 done", "24 left"]);
	}
	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.goto(`${zelda}&mockTicks=0&mockLogic=stopped`);
	await expect(legend(page)).toHaveText(["7 faites", "24 restantes"]);
	expect(errors).toEqual([]);
});

test("a connection problem shows under the game's name", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockChatDown=1`);
	const main = page.getByRole("main");
	await expect(main.getByText("Pokemon Emerald")).toBeVisible();
	await expect(main.getByText(/^Reconnecting in \ds$/)).toBeVisible();
	await page.goto(QUIET);
	await expect(main.getByText("Pokemon Emerald")).toBeVisible();
	await expect(main.getByText(/^Reconnecting/)).toHaveCount(0);
});

test("a hinted check says who needs what, until the item is found, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(QUIET);
	await show(page, "All left");
	await region(page, "Route 104").getByRole("heading").click();
	const item = (n: number) =>
		region(page, "Route 104")
			.getByRole("listitem")
			.filter({ hasText: `Route 104 - Item ${n}` });
	await expect(item(2)).toContainText("Hinted: Ash needs Morph Ball here");
	await expect(item(1)).not.toContainText("Hinted");

	await page.evaluate(async () => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		type Found = { hints: { found: boolean }[] };
		const o = (await invoke("get_overview")) as Found;
		const payload = {
			...o,
			hints: o.hints.map((h) => ({ ...h, found: true })),
		};
		await invoke("plugin:event|emit", { event: "overview", payload });
	});
	await expect(checksSection(page).getByText("Hinted")).toHaveCount(0);
	await expect(item(2)).toBeVisible();

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.goto(`${QUIET}&mockLogic=no_apworld`);
	await expect(
		checksSection(page).getByText("Indice : Morph Ball est ici, pour Ash"),
	).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("the items tab: each item once with its kind, number, last sender and time; filters and sorts", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(QUIET);
	await expect(tab(page, "Checks")).toHaveAttribute("aria-current", "true");
	await expect(tab(page, "Items received")).toHaveText("Items received 7");
	await tab(page, "Items received").click();
	await expect(page).toHaveURL(/tab=items/);
	await expect(checksSection(page)).toHaveCount(0);
	const items = page.getByRole("region", { name: "Items received" });
	const rows = items.getByRole("row").filter({ has: page.getByRole("cell") });
	const names = items.getByRole("rowheader");
	await expect(rows).toHaveText([
		"Surf (progression)1from AshEarlier",
		"Potion (filler)4from yourselfEarlier",
		"Stone Badge (progression)1from MistyEarlier",
		"Acro Bike (useful)1from AshEarlier",
	]);
	// Each kind has its colour.
	const colour = (name: string) =>
		names
			.locator("span[title]", { hasText: name })
			.evaluate((el) => getComputedStyle(el).color);
	expect(
		new Set([
			await colour("Surf"),
			await colour("Potion"),
			await colour("Acro Bike"),
		]).size,
	).toBe(3);

	await items.getByRole("button", { name: "Received" }).click();
	await expect(names.first()).toContainText("Potion");
	await items.getByRole("button", { name: "Item", exact: true }).click();
	await expect(names.first()).toContainText("Acro Bike");
	await items.getByRole("button", { name: "When" }).click();

	await items.getByRole("button", { name: "Progression" }).click();
	await expect(names).toHaveText([
		"Surf (progression)",
		"Stone Badge (progression)",
	]);
	// Its shortcut is that of the checks' filter.
	await page.keyboard.press("/");
	await expect(items.getByRole("searchbox")).toBeFocused();
	await page.keyboard.type("stone");
	await expect(names).toHaveText(["Stone Badge (progression)"]);
	await page.keyboard.type("x");
	await expect(items.getByRole("status")).toHaveText(
		"No item matches these filters",
	);
	await items.getByRole("searchbox").fill("");
	await items.getByRole("button", { name: "All", exact: true }).click();

	// The mock sends this game its first item at the 11th tick.
	for (let i = 0; i < 11; i++) await tick(page);
	await expect(rows.first()).toHaveText("Rupee (filler)1from Lucasnow");
	await expect(tab(page, "Items received")).toHaveText("Items received 8");
	await noHorizontalScroll(page);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.reload();
	await expect(
		page
			.getByRole("region", { name: "Objets reçus" })
			.getByRole("columnheader"),
	).toHaveText(["Objet", "Reçus", "Le dernier", "Quand"]);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("going to another tab and back keeps the regions you opened", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(QUIET);
	await show(page, "All left");
	await region(page, "Route 104").getByRole("heading").click();
	const checks = region(page, "Route 104").getByRole("listitem");
	const count = await checks.count();
	expect(count).toBeGreaterThan(0);
	await tab(page, "Hints").click();
	await tab(page, "Checks").click();
	await expect(checks).toHaveCount(count);
});

test("only the checks near the screen are drawn when there are thousands", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockRegions=700&mockLogic=no_apworld`);
	const checks = checksSection(page).getByRole("listitem");
	await expect(checks.first()).toBeVisible();
	const drawn = await checks.count();
	expect(drawn).toBeGreaterThan(40);
	expect(drawn).toBeLessThan(300);
	const first = await checks.first().textContent();
	const column = page.locator("[data-scroll-restoration-id=page]");
	await column.evaluate((el) => el.scrollTo(0, el.scrollHeight));
	await expect(checks.last()).toBeInViewport();
	await expect(checks.getByText(first ?? "", { exact: true })).toHaveCount(0);
	expect(await checks.count()).toBeLessThan(300);

	// What has the focus stays, wherever you scroll.
	const button = checks.last().getByRole("button");
	await button.focus();
	await column.evaluate((el) => el.scrollTo(0, 0));
	await expect(checks.first()).toHaveText(first ?? "");
	await expect(page.locator(":focus")).toHaveAttribute(
		"aria-label",
		/^Request a hint for/,
	);
	expect(errors).toEqual([]);
});

/** Sends the page the room's overview with these hints. */
const sendHints = (page: Page, hints: object[]) =>
	page.evaluate(async (hints) => {
		const { invoke } = (window as unknown as MockWindow).__TAURI_INTERNALS__;
		const o = (await invoke("get_overview")) as object;
		await invoke("plugin:event|emit", {
			event: "overview",
			payload: { ...o, hints },
		});
	}, hints);

test("the hints tab: what the game needs, what others need from it, its points and filters, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(QUIET);
	await expect(tab(page, "Hints")).toHaveText("Hints 3");
	await tab(page, "Hints").click();
	const en = page.getByRole("region", { name: "Hints" });
	const items = (table: string) =>
		en.getByRole("table", { name: table, exact: true }).getByRole("rowheader");
	await expect(en).toContainText("12 points, one costs 5");
	// Not the one already found.
	await expect(items("Items you need")).toHaveText([
		/^Mach Bike \(progression\)/,
	]);
	await expect(items("Items others need from you")).toHaveText([
		/^Morph Ball \(progression\)/,
		/^Progressive Glove \(progression\)/,
	]);
	await en.getByRole("searchbox").fill("rusturf");
	await expect(en.getByRole("rowheader")).toHaveText([/^Progressive Glove/]);
	await en.getByRole("searchbox").fill("");
	await en.getByRole("button", { name: "Found", exact: true }).click();
	await expect(page).toHaveURL(/state=found/);
	await expect(en.getByRole("rowheader")).toHaveText([/^Acro Bike/]);
	await en.getByRole("button", { name: "To find" }).click();

	await sendHints(page, []);
	await expect(en.getByRole("status")).toHaveText("No hints left to find");
	await expect(tab(page, "Hints")).toHaveText("Hints 0");

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.goto(`${QUIET}&tab=hints`);
	const fr = page.getByRole("region", { name: "Indices" });
	await expect(fr).toContainText("12 points, 5 par indice");
	await expect(fr.getByRole("rowheader")).toHaveCount(3);
	await noHorizontalScroll(page);
	await page.goto(`${QUIET}&tab=hints&mockHints=0`);
	await expect(fr).toContainText("Aucun indice à trouver");
	expect(errors).toEqual([]);
});

test("/ goes to the filter from anywhere on a game's page, and is typed in a field", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(QUIET);
	const filter = checksSection(page).getByRole("searchbox");
	await expect(filter).toBeVisible();
	await page.keyboard.press("/");
	await expect(filter).toBeFocused();
	await expect(filter).toHaveValue("");
	await page.keyboard.type("a/b");
	await expect(filter).toHaveValue("a/b");
	await page.keyboard.press("Alt+c");
	await page.keyboard.type("/");
	await expect(page.locator("#chat-input")).toHaveValue("/");

	// Not behind an open dialog, nor on a page without the filter.
	await page.keyboard.press("Escape");
	await page.keyboard.press("?");
	await page.keyboard.press("/");
	await expect(filter).not.toBeFocused();
	await expect(page.getByRole("dialog")).toBeVisible();
	await page.keyboard.press("Alt+0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await page.keyboard.press("/");
	await expect(page.locator("input:focus")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("each view says when it is empty, EN and FR", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockLogic=Stuck`);
	const status = checksSection(page).getByRole("status");
	await expect(status).toHaveText("Nothing is in logic right now");
	await show(page, "Done");
	await expect(status).toHaveText("No check is done yet");
	await show(page, "All left");
	await expect(status).toBeEmpty();
	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	// Also in the other language: the view is in the address.
	await page.reload();
	await expect(viewButton(page, "Restantes")).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await show(page, "En logique");
	await expect(status).toHaveText("Rien n'est en logique pour le moment");
	await show(page, "Faites");
	await expect(status).toHaveText("Aucune vérification n'est encore faite");
	expect(errors).toEqual([]);
});

/** Answers every `get_slot` with the check `id` done. */
const finish = (page: Page, ...ids: number[]) =>
	page.evaluate((ids) => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		type Slot = {
			logic: { detail: { in_logic: number } };
			missing: { id: number; in_logic: boolean }[];
			done: object[];
		};
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			const answer = await invoke(cmd, ...rest);
			if (cmd !== "get_slot") return answer;
			const s = answer as Slot;
			const now = s.missing.filter((c) => ids.includes(c.id));
			s.missing = s.missing.filter((c) => !ids.includes(c.id));
			s.done.push(...now.map(({ in_logic: _, ...c }) => c));
			s.logic.detail.in_logic = s.missing.filter((c) => c.in_logic).length;
			return s;
		};
	}, ids);

test("a check that gets done moves to Done, and the focus stays in the list when its region goes", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await openQuiet(page);
	const names = checksSection(page).getByRole("heading", { level: 3 });
	await expect(names).toHaveText(["Granite Cave", "Meteor Falls"]);
	const granite = region(page, "Granite Cave");
	await granite.locator("summary").focus();
	await finish(page, 1001);
	await tick(page);
	await expect(granite.locator("li")).toHaveCount(2);
	await expect(granite.locator("summary")).toBeFocused();

	// Its last ones: the next region takes its place and the focus.
	await finish(page, 1002, 1003);
	await tick(page);
	await expect(names).toHaveText(["Meteor Falls", "Mt. Chimney"]);
	await expect(region(page, "Meteor Falls").locator("summary")).toBeFocused();

	await show(page, "Done");
	await expect(names).toHaveText(["Granite Cave"]);
	await expect(granite).toContainText("3 done");
	expect(errors).toEqual([]);
});

test("the view stays through updates, also while the logic loads again", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockLogic=stopped`);
	await expect(viewButton(page, "In logic")).toHaveCount(0);
	await expect(viewButton(page, "All left")).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(checksSection(page).locator("details")).toHaveCount(0);
	await show(page, "Done");
	await page.getByRole("button", { name: "Retry" }).click();
	await tick(page);
	await expect(viewButton(page, "In logic")).toBeVisible();
	await expect(viewButton(page, "Done")).toHaveAttribute(
		"aria-pressed",
		"true",
	);
});

const hintDialog = (page: Page) =>
	page.getByRole("dialog", {
		name: /^(Request a hint|Demander un indice) (for|pour) Gravi_\w+$/,
	});
const hintName = (page: Page) => hintDialog(page).getByLabel(/^(Name|Nom)$/);
const sendHint = (page: Page) =>
	hintDialog(page).getByRole("button", {
		name: /^(Request hint|Demander l'indice)$/,
	});
/** The button at the end of a check's row. */
const bulb = (page: Page, check: string) =>
	checksSection(page).getByRole("button", {
		name: `Request a hint for ${check}`,
		exact: true,
	});

test("Alt+R asks for an item: Enter sends it once, and the hint appears on the page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await openQuiet(page);
	const mute = muteButton(page);
	await mute.focus();
	await page.keyboard.press("Alt+r");
	await expect(hintDialog(page)).toContainText("12 points, one costs 5");
	await expect(hintName(page)).toBeFocused();
	await expect(hintName(page)).toHaveValue("");
	await page.keyboard.press("Enter");
	await page.keyboard.type("Surf");
	await expect(sendHint(page)).toBeEnabled();
	expect(await calls(page, "request_hint")).toEqual([]);

	// Again before the answer, then after it.
	const answer = await holdNext(page, "request_hint");
	await page.keyboard.press("Enter");
	await page.keyboard.press("Enter");
	await answer();
	await page.keyboard.press("Enter");
	const status = hintDialog(page).getByRole("status");
	await expect(status).toHaveText(
		"Hint requested: it appears in Gravi_Emerald's hints when the server answers.",
	);
	expect(await calls(page, "request_hint")).toEqual([
		{ name: "Gravi_Emerald", kind: "Item", target: "Surf" },
	]);
	await tick(page);
	await expect(hintDialog(page)).toContainText("7 points, one costs 5");
	await page.keyboard.press("Escape");
	await expect(hintDialog(page)).toBeHidden();
	await expect(mute).toBeFocused();
	await expect(tab(page, "Hints")).toHaveText("Hints 4");

	// Opened again, it is empty.
	await page
		.getByRole("button", { name: "Request a hint", exact: true })
		.click();
	await expect(status).toBeEmpty();
	await hintDialog(page).getByRole("button", { name: "Close" }).click();
	await expect(hintDialog(page)).toBeHidden();
	expect(errors).toEqual([]);
});

test("a check's bulb only opens the form, filled in; once hinted, the next bulb has the focus", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await openQuiet(page);
	await show(page, "All left");
	await region(page, "Route 104").getByRole("heading").click();
	// Hinted already.
	await expect(bulb(page, "Route 104 - Item 2")).toHaveCount(0);

	// Held down, Enter repeats: none of them may send.
	await bulb(page, "Route 104 - Item 1").focus();
	for (let i = 0; i < 4; i++) await page.keyboard.down("Enter");
	await page.keyboard.up("Enter");
	await expect(hintDialog(page)).toBeVisible();
	await expect(hintDialog(page).getByLabel("About")).toHaveValue("Location");
	await expect(hintName(page)).toHaveValue("Route 104 - Item 1");
	await expect(sendHint(page)).toBeEnabled();
	await page.keyboard.press("Enter");
	// The second half of a double click on a bulb that is where the form then has this button.
	const box = await sendHint(page).boundingBox();
	if (!box) throw new Error("no box");
	await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
	await page.mouse.down({ clickCount: 2 });
	await page.mouse.up({ clickCount: 2 });
	expect(await calls(page, "request_hint")).toEqual([]);

	await sendHint(page).dblclick();
	await expect(hintDialog(page).getByRole("status")).toContainText(
		"Hint requested",
	);
	expect(await calls(page, "request_hint")).toEqual([
		{
			name: "Gravi_Emerald",
			kind: "Location",
			target: "Route 104 - Item 1",
		},
	]);
	await tick(page);
	await expect(
		region(page, "Route 104").getByText("Hinted:", { exact: false }),
	).toHaveCount(2);
	await expect(sendHint(page)).toBeFocused();
	await page.keyboard.press("Escape");
	await expect(bulb(page, "Route 104 - Item 1")).toHaveCount(0);
	await expect(bulb(page, "Route 104 - Item 3")).toBeFocused();
	expect(errors).toEqual([]);
});

test("closing the hint form gives the focus to what took the place of a check that got done meanwhile", async ({
	page,
}) => {
	await useLocale(page, "en");
	await openQuiet(page);
	const granite = region(page, "Granite Cave");
	const [first, second] = await granite
		.getByRole("button")
		.evaluateAll((els) => els.map((el) => el.getAttribute("aria-label")));
	await granite.getByRole("button", { name: first ?? "" }).click();
	await expect(hintDialog(page)).toBeVisible();
	await finish(page, 1001);
	await tick(page);
	await expect(granite.locator("li")).toHaveCount(2);
	await expect(hintDialog(page)).toBeVisible();
	await page.keyboard.press("Escape");
	await expect(
		granite.getByRole("button", { name: second ?? "" }),
	).toBeFocused();

	await show(page, "Done");
	await expect(granite.locator("li")).toHaveCount(1);
	await expect(granite.getByRole("button")).toHaveCount(0);
});

test("the hint form of a game says why it can't send, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	const status = hintDialog(page).getByRole("status");
	const ask = page.getByRole("button", {
		name: /^(Request a hint|Demander un indice)$/,
	});
	await page.goto(`${QUIET}&mockChatDown=1`);
	await ask.click();
	await expect(status).toHaveText(
		"Not sent: Gravi_Emerald isn't connected to the room.",
	);
	await expect(sendHint(page)).toBeDisabled();

	await page.goto(QUIET.replace("Emerald", "Zelda"));
	await ask.click();
	await expect(hintDialog(page)).toContainText("2 points, one costs 6");
	await expect(status).toHaveText(
		"Not enough hint points: Gravi_Zelda can't pay for a hint yet.",
	);
	await hintName(page).fill("Hookshot");
	await page.keyboard.press("Enter");
	expect(await calls(page, "request_hint")).toEqual([]);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.goto(`${QUIET}&mockHintError=NotEnoughPoints`);
	await ask.click();
	await hintName(page).fill("Surf");
	await sendHint(page).click();
	await expect(status).toHaveText(
		"Pas assez de points d'indice : Gravi_Emerald ne peut pas encore payer un indice.",
	);
	await expect(hintName(page)).toHaveValue("Surf");
	await expect(hintDialog(page)).toBeInViewport({ ratio: 1 });
	expect(errors).toEqual([]);
});

test("Alt+R works on a game's page only, and going to another game closes the form", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await openQuiet(page);
	const dialogs = page.locator("dialog[open]");
	await page.keyboard.press("Alt+r");
	await hintName(page).fill("Surf");
	await page.keyboard.press("Alt+2");
	const main = page.getByRole("main");
	await expect(
		main.getByRole("heading", { name: "Gravi_Zelda", exact: true }),
	).toBeVisible();
	await expect(dialogs).toHaveCount(0);
	await page.keyboard.press("Alt+r");
	await expect(
		page.getByRole("dialog", { name: "Request a hint for Gravi_Zelda" }),
	).toBeVisible();
	await expect(hintName(page)).toHaveValue("");

	for (const [keys, title] of [
		["Alt+h", "Hints"],
		["Alt+0", "Room overview"],
	]) {
		await page.keyboard.press(keys);
		await expect(main.getByRole("heading", { name: title })).toBeVisible();
		await page.keyboard.press("Alt+r");
		await expect(dialogs).toHaveCount(0);
	}
	expect(errors).toEqual([]);
});

for (const [state, en, fr] of [
	["Connecting", "Connecting", "Connexion…"],
	["Refused", "Refused: InvalidSlot", "Refusé : InvalidSlot"],
])
	test(`a game that never connected claims nothing it doesn't know: ${state}, EN and FR`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		const params = `mockRooms=1&mockActive=1&mockTicks=0&mockNeverConnected=${state}`;
		const main = page.getByRole("main");
		for (const [locale, why, not, done] of [
			["en", en, "Not connected", "Done"],
			["fr", fr, "Non connecté", "Faites"],
		] as const) {
			await page.addInitScript(
				(l) => localStorage.setItem("PARAGLIDE_LOCALE", l),
				locale,
			);
			await page.goto(`/room/room-1/slot/Gravi_Emerald?${params}`);
			const status = checksSection(page).getByRole("status");
			await expect(main.getByText(why, { exact: true })).toBeVisible();
			await expect(status).toHaveText(not);
			await show(page, done);
			await expect(status).toHaveText(not);
			await tab(page, "(Items received|Objets reçus)").click();
			const items = page.getByRole("region", {
				name: /^(Items received|Objets reçus)$/,
			});
			await expect(items.getByText(not)).toBeVisible();
			await tab(page, "(Hints|Indices)").click();
			const hints = page.getByRole("region", { name: /^(Hints|Indices)$/ });
			// Another of your games knows of this one.
			await expect(hints.getByRole("rowheader")).toHaveCount(1);
			await expect(main).not.toContainText(
				/\b0\b|Loading|Chargement|No items|Aucun/,
			);
			await noHorizontalScroll(page);

			await page.goto(`/?${params}`);
			const row = main.getByRole("row", { name: /^Gravi_Emerald/ });
			await expect(row.getByRole("rowheader")).toHaveText(
				`Gravi_Emerald ${why}`,
			);
			// Checks, logic, hints, last item.
			await expect(row.getByRole("cell")).toHaveText(["—", "—", "—", "—"]);
			await expect(
				page.getByRole("navigation").getByRole("link", { name: /^Gravi_E/ }),
			).toHaveAccessibleName(
				// The strip's panel also has the game.
				new RegExp(`^Gravi_Emerald ${not} Alt 1( Pokemon Emerald)?$`),
			);
		}

		// What isn't known isn't "not received" either.
		await page.keyboard.press("Control+k");
		await page.keyboard.type("surf");
		await expect(page.getByRole("dialog").getByRole("status")).toHaveText(
			"Aucun résultat",
		);
		expect(errors).toEqual([]);
	});

test("the hint form of a game that never connected gives no points", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(`${QUIET}&mockNeverConnected=Connecting`);
	await expect(checksSection(page)).toBeVisible();
	await page.keyboard.press("Alt+r");
	await expect(hintDialog(page).getByRole("status")).toHaveText(
		"Not sent: Gravi_Emerald isn't connected to the room.",
	);
	await expect(hintDialog(page)).not.toContainText("points");
});
