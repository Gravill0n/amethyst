import { expect, type Page, test } from "@playwright/test";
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
function slotRows(page: Page) {
	return page.getByRole("row").filter({ has: page.getByRole("rowheader") });
}

/** The `done` part of a row's "done/total" checks cell. */
async function done(page: Page, player: RegExp) {
	const text = await page
		.getByRole("row", { name: player })
		.getByRole("cell")
		.nth(2)
		.textContent();
	return Number(text?.split("/")[0]);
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

test("active room opens live, disconnects, stays off after reload, reopens", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");

	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(slotRows(page)).toHaveCount(12);
	for (const col of [
		"Player",
		"Game",
		"Connection",
		"Checks",
		"In logic",
		"Status",
		"Last item sent",
	])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	await expect(page.getByRole("columnheader")).toHaveCount(7 + 2);
	await expect(
		page
			.getByRole("columnheader", { name: "Last item sent" })
			.getByRole("button"),
	).toHaveAttribute("title", /last sent an item/);
	// Gravi_Zelda sends on the first tick.
	const zeldaSent = page
		.getByRole("row", { name: /^Gravi_Zelda/ })
		.getByRole("cell")
		.nth(5);
	await expect(zeldaSent).toHaveText("—");
	await expect(page.getByRole("row", { name: /^Ash/ })).toContainText(
		"Super Metroid",
	);

	const before = await done(page, /^Gravi_Zelda/);
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	const ticked = await done(page, /^Gravi_Zelda/);
	await tick(page);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(ticked);

	await expect(page.getByRole("row", { name: /^Misty/ })).toContainText(
		/Reconnecting in \d+s/,
	);
	await expect(page.getByRole("row", { name: /^Zelda/ })).toContainText(
		"Refused: InvalidSlot",
	);
	await expect(
		page.getByRole("row", { name: /^Gary/ }).getByRole("cell").nth(4),
	).toHaveText("Goal");
	await expect(
		page
			.getByRole("row", { name: /^Gravi_Emerald/ })
			.getByRole("cell")
			.nth(5),
	).toHaveText("—");
	await expect(zeldaSent).toHaveText(/ ago$|^now$/);
	await expect(page.getByText("Connected 10/12")).toBeVisible();
	await noHorizontalScroll(page);

	await page.getByRole("button", { name: "Disconnect" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	const room = page.getByRole("listitem", { name: "Room 1" });
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Active");

	await page.reload();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(room).toBeVisible();
	await expect(room).not.toContainText("Active");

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
		"Password rejected: remove this room and add it again.",
	);
	await expect(slotRows(page)).toHaveCount(12);
	const before = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText("Password unavailable");
	await expect(slotRows(page)).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("French overview", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await expect(page.getByRole("alert")).toContainText("Mot de passe refusé");
	for (const col of [
		"Joueur",
		"Jeu",
		"Connexion",
		"Vérifications",
		"En logique",
		"Statut",
		"Dernier objet envoyé",
	])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	await expect(page.getByRole("row", { name: /^Misty/ })).toContainText(
		/Reconnexion dans \d+ s/,
	);
	await expect(page.getByRole("row", { name: /^Zelda/ })).toContainText(
		"Refusé : InvalidSlot",
	);
	await expect(page.getByText("Connectés 10/12")).toBeVisible();
	await expect(page.getByRole("button", { name: "Déconnecter" })).toBeVisible();
	await expect(page.getByRole("table")).not.toContainText(ENGLISH);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("alert")).toContainText(
		"Mot de passe indisponible",
	);
	expect(errors).toEqual([]);
});

/** Overview words that must not leak into the French table and summary. */
const ENGLISH =
	/\b(Player|Game|Connection|Checks|Status|Last|Your slots|Others|Connected|Connecting|Reconnecting|Refused|Unknown|Ready|Playing|Goal|Web tracker|ago|now|In logic|No logic|Loading)\b/;

/** One atomic read of every slot row's cells: [player, game, state, checks, in logic, status, last sent]. */
async function table(page: Page) {
	return slotRows(page).evaluateAll((rows) =>
		rows.map((r) =>
			[...r.querySelectorAll("th, td")].map((c) => c.textContent ?? ""),
		),
	);
}

function percent(checks: string) {
	const [done, total] = checks.split("/").map(Number);
	return total > 0 ? done / total : -1;
}

/** The mock room has 2 of yours (Gravi_Emerald, Gravi_Zelda). */
const MINE = 2;

/** Yours first, then each group in `ok(prev, next)` order. */
async function expectOrder(
	page: Page,
	ok: (a: string[], b: string[]) => boolean,
) {
	const rows = await table(page);
	const mine = rows.filter((r) => r[0].startsWith("Gravi_"));
	expect(mine).toHaveLength(MINE);
	expect(rows.slice(0, MINE)).toEqual(mine);
	for (const group of [rows.slice(0, MINE), rows.slice(MINE)])
		for (let i = 1; i < group.length; i++)
			expect(ok(group[i - 1], group[i]), `${group[i - 1]} → ${group[i]}`).toBe(
				true,
			);
}

/** Rows with a last item sent never follow one without. */
const sentFirst = (a: string[], b: string[]) => !(a[6] === "—" && b[6] !== "—");

test("sorts by header, pins your slots, EN then FR", async ({ page }) => {
	const errors = trackErrors(page);
	// Only the first load: the FR switch below must survive its reload.
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(slotRows(page)).toHaveCount(12);

	const header = (name: string) =>
		page.getByRole("columnheader", { name, exact: true });
	await expect(header("Your slots")).toBeVisible();
	await expect(header("Others")).toBeVisible();
	await expect(header("Player")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Connection")).not.toHaveAttribute("aria-sort");
	await expectOrder(page, (a, b) => a[0].localeCompare(b[0]) <= 0);

	await header("Checks").getByRole("button").click();
	await expect(header("Checks")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Player")).toHaveAttribute("aria-sort", "none");
	await expectOrder(page, (a, b) => percent(a[3]) <= percent(b[3]));
	await header("Checks").getByRole("button").click();
	await expect(header("Checks")).toHaveAttribute("aria-sort", "descending");
	await expectOrder(page, (a, b) => percent(a[3]) >= percent(b[3]));

	await header("Game").getByRole("button").focus();
	await page.keyboard.press("Enter");
	await expect(header("Game")).toHaveAttribute("aria-sort", "ascending");
	await expect(header("Checks")).toHaveAttribute("aria-sort", "none");
	await expectOrder(page, (a, b) => a[1].localeCompare(b[1]) <= 0);

	// Ticks give a few slots a last item sent; nulls sort last both ways.
	await expect
		.poll(async () => {
			await tick(page);
			return (await table(page)).filter((r) => r[6] !== "—").length;
		})
		.toBeGreaterThan(1);
	await header("Last item sent").getByRole("button").click();
	await expect(header("Last item sent")).toHaveAttribute(
		"aria-sort",
		"ascending",
	);
	await expectOrder(page, sentFirst);
	await header("Last item sent").getByRole("button").click();
	await expect(header("Last item sent")).toHaveAttribute(
		"aria-sort",
		"descending",
	);
	await expectOrder(page, sentFirst);

	await header("Game").getByRole("button").click();
	await page.reload();
	await expect(slotRows(page)).toHaveCount(12);
	await expect(header("Game")).toHaveAttribute("aria-sort", "ascending");
	await expectOrder(page, (a, b) => a[1].localeCompare(b[1]) <= 0);
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(header("Vos emplacements")).toBeVisible();
	await expect(header("Autres joueurs")).toBeVisible();
	await expect(header("Dernier objet envoyé")).toBeVisible();
	await expect(header("Jeu")).toHaveAttribute("aria-sort", "ascending");
	await expect(page.getByRole("table")).not.toContainText(ENGLISH);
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
	const state = (player: RegExp) =>
		page.getByRole("row", { name: player }).getByRole("cell").nth(1);
	await expect(state(/^Ash/)).toHaveText(/^Web tracker · \d+ seconds ago$/);
	await expect(state(/^Gravi_Zelda/)).toHaveText("Connected");
	await expect(
		page.getByText("Connected 2/2 · 10 via web tracker"),
	).toBeVisible();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(state(/^Ash/)).toHaveText(/^Suivi web · il y a \d+ secondes$/);
	await expect(
		page.getByText("Connectés 2/2 · 10 via le suivi web"),
	).toBeVisible();
	await expect(page.getByRole("table")).not.toContainText(ENGLISH);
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
		"/?mockRooms=1&mockActive=1&mockWebTracker=1&mockPortChanged=1",
	);
	await expect(slotRows(page)).toHaveCount(12);
	const notice = page.getByRole("status").filter({ hasText: "Port" });
	await expect(notice).toHaveText("Port changed: now archipelago.gg:38282");
	await expect(notice).toHaveAttribute("aria-live", "polite");
	// One real (2 s interval) tick later the table is still live and the notice still there.
	const before = await done(page, /^Gravi_Zelda/);
	await expect.poll(() => done(page, /^Gravi_Zelda/)).toBeGreaterThan(before);
	await expect(notice).toBeVisible();
	await noHorizontalScroll(page);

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

/** A slot row's "In logic" cell. */
function logic(page: Page, player: RegExp) {
	return page.getByRole("row", { name: player }).getByRole("cell").nth(3);
}

test("in logic column: count, labels, sort, reasons, EN then FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(slotRows(page)).toHaveCount(12);

	const emerald = logic(page, /^Gravi_Emerald/);
	await expect(emerald).toHaveText(/^\d+$/);
	const zelda = logic(page, /^Gravi_Zelda/);
	await expect(zelda).toHaveText("3");
	const others = (await table(page)).filter((r) => !r[0].startsWith("Gravi_"));
	expect(others.map((r) => r[4])).toEqual(others.map(() => "—"));

	const before = Number(await emerald.textContent());
	await tick(page);
	await expect
		.poll(async () => Number(await emerald.textContent()))
		.toBeGreaterThan(before);

	const header = page.getByRole("columnheader", {
		name: "In logic",
		exact: true,
	});
	await expect(header.getByRole("button")).toHaveAttribute(
		"title",
		/reach now/,
	);
	for (const [dir, mine] of [
		["ascending", ["Gravi_Zelda", "Gravi_Emerald"]],
		["descending", ["Gravi_Emerald", "Gravi_Zelda"]],
	] as const) {
		await header.getByRole("button").click();
		await expect(header).toHaveAttribute("aria-sort", dir);
		const rows = await table(page);
		expect(rows.slice(0, 2).map((r) => r[0])).toEqual(mine);
	}
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Loading");
	await expect(emerald).toHaveText("Loading…");
	await expect(zelda).toHaveText("3");

	// One slot's reason: on hover, and in the cell's text for screen readers.
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=needs_yaml");
	await expect(emerald.getByTitle("This slot's YAML is needed")).toBeVisible();
	await expect(emerald).toHaveText("No logic (This slot's YAML is needed)");
	await expect(zelda).toHaveText("3");
	await expect(page.getByText(/· 1 stuck$/)).toHaveCount(0);
	await noHorizontalScroll(page);

	// The room's.
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=no_archipelago");
	for (const cell of [emerald, zelda])
		await expect(cell).toHaveText("No logic (Archipelago wasn't found)");

	await switchLocale(page, "fr");
	await expect(
		page.getByRole("columnheader", { name: "En logique", exact: true }),
	).toBeVisible();
	for (const cell of [emerald, zelda]) {
		await expect(cell).toHaveText(
			"Aucune logique (Archipelago est introuvable)",
		);
		await expect(cell.getByTitle("Archipelago est introuvable")).toBeVisible();
	}
	await expect(page.getByRole("table")).not.toContainText(ENGLISH);
	await noHorizontalScroll(page);
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Loading");
	await expect(emerald).toHaveText("Chargement…");

	expect(errors).toEqual([]);
});

test("stuck slot: badge next to its 0, counted in the summary, EN then FR", async ({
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
	await expect(emerald).toContainText(/^0/);
	await expect(page.getByRole("table").getByText("Stuck")).toHaveCount(1);
	await expect(page.getByText(/· 1 stuck$/)).toBeVisible();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await expect(emerald.getByText("Bloqué", { exact: true })).toBeVisible();
	await expect(page.getByText(/· 1 bloqué$/)).toBeVisible();

	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("table").getByText("Bloqué")).toHaveCount(0);
	await expect(page.getByText(/bloqué/)).toHaveCount(0);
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

	const show = page.getByLabel("Show", { exact: true });
	await expect(show).toHaveValue("all");
	await show.focus();
	await expect(show).toBeFocused();
	await show.selectOption({ label: "With checks in logic" });
	await expect(slotRows(page)).toHaveCount(1);
	await expect(slotRows(page)).toHaveText([/^Gravi_Zelda/]);
	await expect(
		page.getByRole("columnheader", { name: "Others", exact: true }),
	).toHaveCount(0);

	const header = page.getByRole("columnheader", {
		name: "In logic",
		exact: true,
	});
	for (const dir of ["ascending", "descending"]) {
		await header.getByRole("button").click();
		await expect(header).toHaveAttribute("aria-sort", dir);
		await expect(slotRows(page)).toHaveText([/^Gravi_Zelda/]);
	}

	await page.reload();
	await expect(show).toHaveValue("in_logic");
	await expect(slotRows(page)).toHaveCount(1);
	await expect(header).toHaveAttribute("aria-sort", "descending");

	await show.selectOption({ label: "Stuck" });
	await expect(page.getByRole("table")).toHaveCount(0);
	await expect(page.getByText("No slot matches this filter")).toBeVisible();
	await noHorizontalScroll(page);

	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=Stuck");
	await expect(show).toHaveValue("stuck");
	await expect(slotRows(page)).toHaveText([/^Gravi_Emerald/]);

	await switchLocale(page, "fr");
	const afficher = page.getByLabel("Afficher", { exact: true });
	await expect(afficher.locator("option:checked")).toHaveText("Bloqués");
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(
		page.getByText("Aucun emplacement ne correspond à ce filtre"),
	).toBeVisible();
	await afficher.selectOption({ label: "Tous les emplacements" });
	await expect(slotRows(page)).toHaveCount(12);
	await expect(page.getByRole("table")).not.toContainText(ENGLISH);

	// An invalid stored value falls back to all.
	await page.evaluate(() => localStorage.setItem("overview_filter", "bogus"));
	await page.reload();
	await expect(afficher).toHaveValue("all");
	await expect(slotRows(page)).toHaveCount(12);

	expect(errors).toEqual([]);
});
