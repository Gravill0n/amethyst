import { expect, type Locator, type Page, test } from "@playwright/test";
import { switchLocale } from "./switch-locale.ts";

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

/** One mock tick now (`window.__mockTick`), instead of waiting for the 2 s interval. The mock is
 * installed by a top-level await, which can finish after the load event. */
async function tick(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(() =>
		(window as unknown as { __mockTick: () => Promise<void> }).__mockTick(),
	);
}

/** Body rows: the ones with a player row header. */
function slotRows(within: Page | Locator) {
	const page = "page" in within ? within.page() : within;
	return within.getByRole("row").filter({ has: page.getByRole("rowheader") });
}

/** The number of checks done in the row of one of your games. */
async function done(page: Page, player: RegExp) {
	return Number.parseInt((await cell(page, player, 0).textContent()) ?? "", 10);
}

/** Your games: checks done, in logic, open hints, last item. Others: game, checks done, status. */
const cell = (page: Page, player: RegExp, i: number) =>
	page.getByRole("row", { name: player }).getByRole("cell").nth(i);

const mine = (page: Page) =>
	page.getByRole("table", { name: /^(Your games|Vos jeux)$/ });
const others = (page: Page) =>
	page.getByRole("table", { name: /^(Other players|Autres joueurs)$/ });
/** A column's header in either table; the last is the other players'. */
const header = (table: Locator, name: string) =>
	table.getByRole("columnheader", { name });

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

test("active room opens live, disconnects, stays off after reload, reopens", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");

	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		"Room overview",
	);
	await expect(mine(page).getByRole("columnheader")).toHaveText([
		"Your games",
		"Checks done",
		"In logic",
		"Hints available",
		"Last item received",
	]);
	await expect(others(page).getByRole("columnheader")).toHaveText([
		"Other players",
		"Game",
		"Checks done",
		"StatusLast sent",
	]);
	await expect(slotRows(mine(page))).toHaveText([
		/^Gravi_Emerald.*Pokemon Emerald/,
		/^Gravi_Zelda.*A Link to the Past/,
	]);
	await expect(cell(page, /^Gravi_Emerald/, 2)).toHaveText("2");
	await expect(cell(page, /^Gravi_Emerald/, 3)).toContainText("Surf");
	// Received before Amethyst connected: no time.
	await expect(cell(page, /^Gravi_Emerald/, 3)).toContainText(/from Ash$/);
	await expect(cell(page, /^Ash/, 0)).toHaveText("Super Metroid");
	await expect(cell(page, /^Ash/, 1)).toHaveText("14 of 120");
	await expect(cell(page, /^Ash/, 2)).toHaveText("Playing");

	const before = await done(page, /^Gravi_Zelda/);
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	const ticked = await done(page, /^Gravi_Zelda/);
	// Ash sends on the second tick, to Misty.
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(ticked);
	await expect(cell(page, /^Ash/, 2)).toHaveText("PlayingLast sent: now");

	// Any player's connection shows when something is wrong with it.
	await expect(cell(page, /^Misty/, 2)).toContainText(/Reconnecting in \d+s/);
	await expect(cell(page, /^Zelda/, 2)).toContainText("Refused: InvalidSlot");
	await expect(cell(page, /^Gary/, 2)).toHaveText("Goal reached");
	await noHorizontalScroll(page);

	await page.getByRole("link", { name: /switch room$/ }).click();
	await page.getByRole("button", { name: "Disconnect" }).click();
	const room = page.getByRole("listitem", { name: "Room 1" });
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Connected");

	await page.reload();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Connected");

	await page.getByRole("button", { name: "Connect to Room 1" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(slotRows(page)).toHaveCount(12);

	expect(errors).toEqual([]);
});

test("password banners keep the table live, in EN and FR", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await expect(page.getByRole("alert")).toHaveText(
		"Password rejected: edit the room to enter the right one. Edit room",
	);
	await expect(slotRows(page)).toHaveCount(12);
	const before = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText("Password unavailable");
	await expect(page.getByRole("table")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("a password that can't be read: trying again says so, or connects", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockTicks=0&mockBanner=PasswordUnavailable&mockNoKeyring=1",
	);
	const again = page.getByRole("button", { name: "Try again" });
	await again.click();
	await expect(
		page.getByRole("alert").filter({ hasText: "still can't be read" }),
	).toBeVisible();
	await expect(again).toBeFocused();
	await noHorizontalScroll(page);

	// The keyring is unlocked.
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockTicks=0&mockBanner=PasswordUnavailable",
	);
	await again.focus();
	await page.keyboard.press("Enter");
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("alert")).toHaveCount(0);
	await expect(page.getByRole("main")).toBeFocused();
	expect(errors).toEqual([]);
});

test("your games: the connection only when it is wrong, a flag once the goal is reached", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockTicks=0&mockMine=12&mockGoalDone=1",
	);
	await expect(slotRows(mine(page))).toHaveCount(12);
	await expect(others(page)).toHaveCount(0);
	const game = (name: RegExp) =>
		page.getByRole("row", { name }).getByRole("rowheader");
	await expect(game(/^Gravi_Emerald/)).toHaveText(
		"Gravi_Emerald Goal reachedPokemon Emerald",
	);
	await expect(game(/^Gravi_Zelda/)).toHaveText(
		"Gravi_Zelda A Link to the Past",
	);
	await expect(game(/^Misty/)).toHaveText(/^Misty Reconnecting in \d+s$/);
	await expect(game(/^Zelda/)).toHaveText("Zelda Refused: InvalidSlot");
	await expect(cell(page, /^Kirby/, 2)).toHaveText("0");
	await expect(cell(page, /^Kirby/, 3)).toHaveText("—");
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("French overview", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await expect(page.getByRole("alert")).toContainText("Mot de passe refusé");
	await expect(mine(page).getByRole("columnheader")).toHaveText([
		"Vos jeux",
		"Vérifications faites",
		"En logique",
		"Indices possibles",
		"Dernier objet reçu",
	]);
	await expect(others(page).getByRole("columnheader")).toHaveText([
		"Autres joueurs",
		"Jeu",
		"Vérifications faites",
		"StatutDernier envoi",
	]);
	await expect(cell(page, /^Misty/, 2)).toContainText(/Reconnexion dans \d+ s/);
	await expect(cell(page, /^Zelda/, 2)).toContainText("Refusé : InvalidSlot");
	await expect(cell(page, /^Gary/, 2)).toContainText("Objectif atteint");
	await expect(page.getByRole("main")).not.toContainText(ENGLISH);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText(
		"Mot de passe indisponible",
	);
	expect(errors).toEqual([]);
});

test("a closed room says so, and is opened again only when asked, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockClosed=1");
	const dialog = page.getByRole("dialog", { name: "The room is closed" });
	await expect(dialog).toBeVisible();
	await expect(dialog).toContainText("doesn't reconnect by itself");
	await dialog.getByRole("button", { name: "Stay offline" }).click();
	await expect(dialog).toBeHidden();
	await expect(mine(page).getByRole("rowheader").first()).toContainText(
		"Room closed",
	);
	// Said once: not at each update, nor on another page.
	await tick(page);
	await page
		.getByRole("link", { name: /^Hints/ })
		.first()
		.click();
	await expect(page.getByRole("heading", { name: "Hints" })).toBeVisible();
	await expect(dialog).toBeHidden();
	await page.goBack();
	const again = page
		.getByRole("main")
		.getByRole("button", { name: "Open it again" });
	await again.click();
	await expect(again).toHaveCount(0);
	await expect(page.getByText("Room closed")).toHaveCount(0);

	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockClosed=fail");
	const fr = page.getByRole("dialog", { name: "Le salon est fermé" });
	await fr.getByRole("button", { name: "Le rouvrir" }).click();
	await expect(fr.getByRole("alert")).toContainText("n'a pas pu être ouvert");
	await page.keyboard.press("Escape");
	await expect(fr).toBeHidden();
	expect(errors).toEqual([]);
});

/** Overview words that must not leak into the French page. */
const ENGLISH =
	/\b(Room|Your games|Other players|Game|Checks|Open|Last|Status|All|Stuck|from|of|Connecting|Reconnecting|Refused|Unknown|Offline|Ready|Playing|Goal|ago|now|In logic|No logic|Loading)\b/;

/** One atomic read of a table's rows, as the texts of their cells, the row header first. */
async function read(table: Locator) {
	return slotRows(table).evaluateAll((rows) =>
		rows.map((r) =>
			[...r.querySelectorAll("th, td")].map((c) => c.textContent ?? ""),
		),
	);
}

function percent(checks: string) {
	const [done, total] = checks.split(" of ").map(Number);
	return done / total;
}

async function expectOrder(
	table: Locator,
	ok: (a: string[], b: string[]) => boolean,
) {
	const rows = await read(table);
	expect(rows.length).toBeGreaterThan(1);
	for (let i = 1; i < rows.length; i++)
		expect(ok(rows[i - 1], rows[i]), `${rows[i - 1]} → ${rows[i]}`).toBe(true);
}

test("one sort for both tables, by any header, kept on reload, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	// Only the first load: the FR switch below must survive its reload.
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockMine=5");
	await expect(slotRows(mine(page))).toHaveCount(5);
	await expect(slotRows(others(page))).toHaveCount(7);
	const both = [mine(page), others(page)];
	const sort = (table: Locator, name: string) =>
		header(table, name).getByRole("button", { name }).click();

	for (const [table, name] of [
		[mine(page), "Your games"],
		[others(page), "Other players"],
	] as const) {
		await expect(header(table, name)).toHaveAttribute("aria-sort", "ascending");
		await expectOrder(table, (a, b) => a[0].localeCompare(b[0]) <= 0);
	}

	// From either table, for both. The checks are cell 1 of yours, 2 of the others'.
	const checks = (table: Locator) => (table === both[0] ? 1 : 2);
	await sort(others(page), "Checks done");
	for (const table of both) {
		await expect(header(table, "Checks done")).toHaveAttribute(
			"aria-sort",
			"ascending",
		);
		const i = checks(table);
		await expectOrder(table, (a, b) => percent(a[i]) <= percent(b[i]));
	}
	await expect(header(mine(page), "Your games")).toHaveAttribute(
		"aria-sort",
		"none",
	);
	await sort(mine(page), "Checks done");
	for (const table of both) {
		await expect(header(table, "Checks done")).toHaveAttribute(
			"aria-sort",
			"descending",
		);
		const i = checks(table);
		await expectOrder(table, (a, b) => percent(a[i]) >= percent(b[i]));
	}

	await sort(mine(page), "Hints available");
	await expectOrder(mine(page), (a, b) => Number(a[3]) <= Number(b[3]));
	await sort(mine(page), "Hints available");
	await expect(header(mine(page), "Hints available")).toHaveAttribute(
		"aria-sort",
		"descending",
	);
	await expectOrder(mine(page), (a, b) => Number(a[3]) >= Number(b[3]));

	// The last header has two sorts. Ticks give some players a last item sent; the rest stay last.
	const last = header(others(page), "Status");
	await sort(others(page), "Status");
	await expect(last).toHaveAttribute("aria-sort", "ascending");
	await expect(slotRows(others(page)).last()).toContainText("Unknown");
	for (let i = 0; i < 9; i++) await tick(page);
	const lastSent = last.getByRole("button", { name: "Last sent" });
	await expect(lastSent).toHaveAttribute("title", /last sent an item/);
	await expect(lastSent).not.toHaveAttribute("aria-current");
	for (const dir of ["ascending", "descending"]) {
		await lastSent.click();
		await expect(last).toHaveAttribute("aria-sort", dir);
		await expect(lastSent).toHaveAttribute("aria-current", "true");
		const sent = (r: string[]) => r[3].includes("Last sent");
		await expectOrder(others(page), (a, b) => sent(a) || !sent(b));
	}

	await header(others(page), "Game").getByRole("button").focus();
	await page.keyboard.press("Enter");
	await expectOrder(others(page), (a, b) => a[1].localeCompare(b[1]) <= 0);
	await page.reload();
	await expect(slotRows(page)).toHaveCount(12);
	await expect(header(others(page), "Game")).toHaveAttribute(
		"aria-sort",
		"ascending",
	);
	await expectOrder(others(page), (a, b) => a[1].localeCompare(b[1]) <= 0);
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(header(others(page), "Jeu")).toHaveAttribute(
		"aria-sort",
		"ascending",
	);
	await noHorizontalScroll(page);

	expect(errors).toEqual([]);
});

test("hosted room: web tracker rows, summary and banner, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockWebTracker=1");
	await expect(slotRows(page)).toHaveCount(12);
	await expect(cell(page, /^Ash/, 2)).toHaveText(/^Playing/);
	await expect(
		page.getByText(
			/across your 2 games\. 10 other players via the web tracker \(now\)\.$/,
		),
	).toBeVisible();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(
		page.getByText(
			/dans vos 2 jeux\. 10 autres joueurs via le suivi web \(maintenant\)\.$/,
		),
	).toBeVisible();
	await expect(page.getByRole("main")).not.toContainText(ENGLISH);
	await noHorizontalScroll(page);

	await page.goto(
		"/?mockRooms=1&mockActive=1&mockWebTracker=1&mockBanner=WebTrackerUnavailable",
	);
	await expect(page.getByRole("alert")).toHaveText(
		"Le suivi web est injoignable. Les lignes des autres joueurs affichent leurs dernières valeurs connues.",
	);
	await expect(slotRows(page)).toHaveCount(12);
	await noHorizontalScroll(page);

	await switchLocale(page, "en");
	await expect(page.getByRole("alert")).toHaveText(
		"The web tracker can't be reached. Other players' rows show their last known values.",
	);
	expect(errors).toEqual([]);
});

test("hosted room: port changed notice, EN and FR, dismissible", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockWebTracker=1&mockPortChanged=1&mockTicks=0",
	);
	await expect(slotRows(page)).toHaveCount(12);
	const notice = page.getByRole("status").filter({ hasText: "Port" });
	await expect(notice).toHaveText("Port changed: now archipelago.gg:38282");
	await expect(notice).toHaveAttribute("aria-live", "polite");
	// One tick later the table is still live and the notice still there.
	const before = await done(page, /^Gravi_Zelda/);
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	await expect(notice).toBeVisible();
	await noHorizontalScroll(page);

	// Dismissed, it stays away through updates, until the port changes again.
	await page.getByRole("button", { name: "Dismiss" }).click();
	await expect(notice).toHaveCount(0);
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBe(before + 2);
	await expect(notice).toHaveCount(0);
	await update(page, {}, { port: 38299 });
	await expect(notice).toHaveText("Port changed: now archipelago.gg:38299");

	await switchLocale(page, "fr");
	await expect(notice).toHaveText(
		"Port modifié : désormais archipelago.gg:38282",
	);
	await expect(slotRows(page)).toHaveCount(12);
	await noHorizontalScroll(page);

	await page.getByRole("button", { name: "Fermer" }).click();
	await expect(page.getByText(/Port modifié/)).toHaveCount(0);
	await expect(slotRows(page)).toHaveCount(12);
	expect(errors).toEqual([]);
});

/** The "In logic" cell of one of your games. */
const logic = (page: Page, player: RegExp) => cell(page, player, 1);

test("in logic column: count, labels, sort, reasons, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(slotRows(page)).toHaveCount(12);

	const emerald = logic(page, /^Gravi_Emerald/);
	await expect(emerald).toHaveText(/^\d+$/);
	const zelda = logic(page, /^Gravi_Zelda/);
	await expect(zelda).toHaveText("3");
	await expect(
		page.getByText("8 checks in logic across your 2 games."),
	).toBeVisible();

	const before = Number(await emerald.textContent());
	await tick(page);
	await expect
		.poll(async () => Number(await emerald.textContent()))
		.toBeGreaterThan(before);

	const column = header(mine(page), "In logic");
	await expect(column.getByRole("button")).toHaveAttribute(
		"title",
		/reach now/,
	);
	for (const [dir, names] of [
		["ascending", ["Gravi_Zelda", "Gravi_Emerald"]],
		["descending", ["Gravi_Emerald", "Gravi_Zelda"]],
	] as const) {
		await column.getByRole("button").click();
		await expect(column).toHaveAttribute("aria-sort", dir);
		await expect(mine(page).getByRole("link")).toHaveText([...names]);
	}
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Loading");
	await expect(emerald.getByText("Loading…")).toBeAttached();
	await expect(zelda).toHaveText("3");

	// One slot's reason: on hover, and in the cell's text for screen readers.
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=needs_yaml");
	await expect(emerald.getByTitle("This slot's YAML is needed")).toBeVisible();
	await expect(emerald).toHaveText("No logic (This slot's YAML is needed)");
	await expect(zelda).toHaveText("3");
	await expect(
		page.getByText("3 checks in logic across 1 of your 2 games."),
	).toBeVisible();
	await noHorizontalScroll(page);

	// The room's.
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=no_archipelago");
	for (const cell of [emerald, zelda])
		await expect(cell).toHaveText("No logic (Archipelago wasn't found)");
	// Nothing to count.
	await expect(page.getByText("2 of your games, seed SEED1")).toBeVisible();

	await switchLocale(page, "fr");
	await expect(header(mine(page), "En logique")).toBeVisible();
	for (const cell of [emerald, zelda]) {
		await expect(cell).toHaveText(
			"Aucune logique (Archipelago est introuvable)",
		);
		await expect(cell.getByTitle("Archipelago est introuvable")).toBeVisible();
	}
	await expect(page.getByRole("main")).not.toContainText(ENGLISH);
	await noHorizontalScroll(page);
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Loading");
	await expect(emerald.getByText("Chargement…")).toBeAttached();

	expect(errors).toEqual([]);
});

test("stuck game: said in place of its 0, and in the summary, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Stuck");
	await expect(slotRows(page)).toHaveCount(12);

	const emerald = logic(page, /^Gravi_Emerald/);
	const badge = emerald.getByText("Stuck", { exact: true });
	await expect(badge).toBeVisible();
	await expect(badge).toHaveAttribute(
		"title",
		/0 checks in logic, goal not done/,
	);
	await expect(emerald).toHaveText("Stuck");
	await expect(page.getByRole("table").getByText("Stuck")).toHaveCount(1);
	await expect(
		page.getByText(
			"3 checks in logic across your 2 games. Gravi_Emerald is stuck.",
		),
	).toBeVisible();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(emerald.getByText("Bloqué", { exact: true })).toBeVisible();
	await expect(page.getByText(/ Gravi_Emerald est bloqué\.$/)).toBeVisible();

	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("table").getByText("Bloqué")).toHaveCount(0);
	await expect(page.getByText(/est bloqué/)).toHaveCount(0);
	await noHorizontalScroll(page);

	expect(errors).toEqual([]);
});

test("filter by checks in logic or stuck, combined with sort, kept on reload, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	// Your first slot has no count yet.
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Loading");
	await expect(slotRows(page)).toHaveCount(12);

	const filter = (name: string) =>
		page
			.getByRole("group", { name: /^(Filter games|Filtrer les jeux)$/ })
			.getByRole("button", { name, exact: true });
	await expect(filter("All")).toHaveAttribute("aria-pressed", "true");
	await filter("In logic").focus();
	await page.keyboard.press("Enter");
	await expect(filter("In logic")).toHaveAttribute("aria-pressed", "true");
	await expect(filter("All")).toHaveAttribute("aria-pressed", "false");
	await expect(slotRows(page)).toHaveCount(1);
	await expect(slotRows(page)).toHaveText([/^Gravi_Zelda/]);
	await expect(others(page)).toHaveCount(0);

	const column = header(mine(page), "In logic");
	for (const dir of ["ascending", "descending"]) {
		await column.getByRole("button").click();
		await expect(column).toHaveAttribute("aria-sort", dir);
		await expect(slotRows(page)).toHaveText([/^Gravi_Zelda/]);
	}

	await page.reload();
	await expect(filter("In logic")).toHaveAttribute("aria-pressed", "true");
	await expect(slotRows(page)).toHaveCount(1);
	await expect(column).toHaveAttribute("aria-sort", "descending");

	await filter("Stuck").click();
	await expect(page.getByRole("table")).toHaveCount(0);
	await expect(page.getByText("No game matches this filter")).toBeVisible();
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Stuck");
	await expect(filter("Stuck")).toHaveAttribute("aria-pressed", "true");
	await expect(slotRows(page)).toHaveText([/^Gravi_Emerald/]);

	await switchLocale(page, "fr");
	await expect(filter("Bloqués")).toHaveAttribute("aria-pressed", "true");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(
		page.getByText("Aucun jeu ne correspond à ce filtre"),
	).toBeVisible();
	await filter("Tous").click();
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("main")).not.toContainText(ENGLISH);

	// An invalid stored value falls back to all.
	await page.evaluate(() => localStorage.setItem("overview_filter", "bogus"));
	await page.reload();
	await expect(filter("Tous")).toHaveAttribute("aria-pressed", "true");
	await expect(slotRows(page)).toHaveCount(12);

	expect(errors).toEqual([]);
});

/** An update of the room in which these games have so many checks in logic, its port changed to
 * `port` and player `offline` never connected. */
const update = (
	page: Page,
	inLogic: Record<string, number>,
	more: { port?: number; offline?: string } = {},
) =>
	page.evaluate(
		async ([inLogic, { port, offline }]) => {
			type Slot = {
				name: string;
				logic: unknown;
				stuck: boolean;
				goal_status: number | null;
			};
			type Room = { slots: Slot[]; notice: unknown };
			const { invoke } = (
				window as unknown as {
					__TAURI_INTERNALS__: {
						invoke: (cmd: string, args?: object) => Promise<Room>;
					};
				}
			).__TAURI_INTERNALS__;
			const payload = await invoke("get_overview");
			if (port)
				payload.notice = {
					kind: "PortChanged",
					detail: { server: `archipelago.gg:${port}` },
				};
			for (const s of payload.slots) {
				if (s.name === offline) s.goal_status = 0;
				const in_logic = inLogic[s.name];
				if (in_logic === undefined) continue;
				s.logic = { kind: "Ready", detail: { in_logic, goal: false } };
				s.stuck = in_logic === 0;
			}
			await invoke("plugin:event|emit", { event: "overview", payload });
		},
		[inLogic, more] as const,
	);

test("the focus stays on the page when an update empties what the filter shows", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	const filter = (name: string) =>
		page
			.getByRole("group", { name: "Filter games" })
			.getByRole("button", { name, exact: true });
	const game = (name: string) => mine(page).getByRole("link", { name });
	await filter("In logic").click();
	await expect(slotRows(page)).toHaveCount(2);
	await game("Gravi_Emerald").focus();
	await update(page, { Gravi_Emerald: 0 });
	await expect(slotRows(page)).toHaveText([/^Gravi_Zelda/]);
	await expect(game("Gravi_Zelda")).toBeFocused();

	// The whole table goes, with the sort button that had the focus.
	await header(mine(page), "Checks").getByRole("button").focus();
	await update(
		page,
		{ Gravi_Emerald: 0, Gravi_Zelda: 0 },
		{ offline: "Lucas" },
	);
	await expect(page.getByText("No game matches this filter")).toBeVisible();
	await expect(filter("Stuck")).toBeFocused();
	await expect(
		page.getByText(
			"0 checks in logic across your 2 games. 2 games are stuck.",
			{ exact: true },
		),
	).toBeVisible();
	// The other players: one was never there.
	await filter("All").click();
	await expect(others(page).getByText("Offline", { exact: true })).toHaveCount(
		1,
	);
	await expect(cell(page, /^Lucas/, 2)).toHaveText("Offline");
	expect(errors).toEqual([]);
});

test("a row that goes while a dialog is open doesn't take the focus back later", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockLogic=Stuck");
	await page.getByRole("button", { name: "Stuck", exact: true }).click();
	const game = mine(page).getByRole("link", { name: "Gravi_Emerald" });
	await game.focus();
	await page.keyboard.press("Control+k");
	await page.keyboard.type("overview");
	await update(page, { Gravi_Emerald: 1 });
	await expect(game).toHaveCount(0);
	// To the page already open.
	await page.keyboard.press("Enter");
	await expect(page.getByRole("dialog")).toHaveCount(0);
	await update(page, { Gravi_Emerald: 0 });
	await expect(game).toBeVisible();
	await expect(page.locator("[data-scroll-restoration-id=page]")).toBeFocused();
});

test("a last item that a game found itself is from yourself, as on its page", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(cell(page, /^Gravi_Emerald/, 3)).toContainText("from Ash");
	await expect(cell(page, /^Gravi_Zelda/, 3)).toContainText("from yourself");
});
