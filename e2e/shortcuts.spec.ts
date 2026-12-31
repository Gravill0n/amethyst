import { expect, type Page, test } from "@playwright/test";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

const inLocale = (page: Page, locale: "en" | "fr") =>
	page.addInitScript(
		(l) => localStorage.setItem("PARAGLIDE_LOCALE", l),
		locale,
	);

const list = (page: Page) =>
	page.getByRole("dialog", {
		name: /^(Keyboard shortcuts|Raccourcis clavier)/,
	});
const chat = (page: Page) => page.locator("#chat-input");
const column = (page: Page) =>
	page.locator("[data-scroll-restoration-id=page]");
const overview = "/?mockRooms=1&mockActive=1&mockTicks=0";
const title = (page: Page, name: string) =>
	page.getByRole("main").getByRole("heading", { name });

for (const [locale, groups] of [
	[
		"en",
		[
			[
				"Move around",
				"Back Alt ←",
				"Forward Alt →",
				"Go to anything Ctrl K",
				"Room overview Alt 0",
				"Your games, in sidebar order Alt 1 to 8",
				"Hints Alt H",
				"Settings Ctrl ,",
			],
			[
				"On any screen",
				"Write in the chat Alt C",
				"Close, or leave a field Esc",
				"This list ?",
			],
			["On a game", "Request a hint Alt R", "Filter checks /"],
		],
	],
	[
		"fr",
		[
			[
				"Se déplacer",
				"Retour Alt ←",
				"Avancer Alt →",
				"Aller où vous voulez Ctrl K",
				"Vue du salon Alt 0",
				"Vos jeux, de haut en bas Alt 1 à 8",
				"Indices Alt H",
				"Réglages Ctrl ,",
			],
			[
				"Sur tous les écrans",
				"Écrire dans la discussion Alt C",
				"Fermer, ou quitter un champ Échap",
				"Cette liste ?",
			],
			["Sur un jeu", "Demander un indice Alt R", "Filtrer les vérifications /"],
		],
	],
] as const)
	test(`? lists the shortcuts and Esc gives the focus back, ${locale}`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await inLocale(page, locale);
		await page.goto(overview);
		const hints = page
			.getByRole("navigation")
			.getByRole("link", { name: /^(Hints|Indices)/ });
		await hints.focus();
		await page.keyboard.press("?");
		await expect(list(page)).toBeVisible();
		const shown = await list(page)
			.locator("section")
			.evaluateAll((els) =>
				els.map((el) =>
					[...el.querySelectorAll("h3, li")].map((e) => e.textContent),
				),
			);
		expect(shown).toEqual(groups);

		// Whole in the window, with nothing to scroll.
		await page.evaluate(() => document.fonts.ready.then(() => {}));
		await expect(list(page)).toBeInViewport({ ratio: 1 });
		expect(
			await list(page).evaluate(
				(el) =>
					el.scrollHeight <= el.clientHeight &&
					el.scrollWidth <= el.clientWidth,
			),
		).toBe(true);

		await page.keyboard.press("Escape");
		await expect(list(page)).toBeHidden();
		await expect(hints).toBeFocused();

		await page.keyboard.press("?");
		await list(page).getByRole("button").click();
		await expect(list(page)).toBeHidden();
		await expect(hints).toBeFocused();
		expect(errors).toEqual([]);
	});

test("in a low window the list scrolls inside, by keyboard too", async ({
	page,
}) => {
	await page.setViewportSize({ width: 900, height: 300 });
	await inLocale(page, "en");
	await page.goto(overview);
	await expect(title(page, "Room overview")).toBeVisible();
	await page.keyboard.press("?");
	await expect(list(page)).toBeInViewport({ ratio: 1 });
	await page.keyboard.press("End");
	await expect(list(page).getByText("Settings")).toBeInViewport({ ratio: 1 });
});

test("? typed in a field or a select opens nothing", async ({ page }) => {
	await inLocale(page, "en");
	await page.goto("/room/room-1/hints?mockRooms=1&mockActive=1&mockTicks=0");
	await chat(page).focus();
	await page.keyboard.type("why?");
	await expect(chat(page)).toHaveValue("why?");
	await expect(list(page)).toBeHidden();
	await page.getByRole("main").getByLabel("Game", { exact: true }).focus();
	await page.keyboard.press("?");
	await expect(list(page)).toBeHidden();
	// A checkbox is not typed in.
	await page.keyboard.press("Control+,");
	await page.getByRole("main").locator("summary").click();
	await page.getByRole("main").getByRole("checkbox").first().focus();
	await page.keyboard.press("?");
	await expect(list(page)).toBeVisible();
});

test("Alt+C writes in the chat from every page, and Esc leaves it with its text kept", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(overview);
	await expect(chat(page)).toBeVisible();
	await expect(
		page.getByRole("region", { name: "Room chat" }).getByText("Alt C"),
	).toBeVisible();
	for (const [keys, url] of [
		["Alt+0", /\/room\/room-1$/],
		["Alt+1", /\/slot\/Gravi_Emerald$/],
		["Alt+h", /\/hints$/],
		["Control+,", /\/settings$/],
	] as const) {
		await page.keyboard.press(keys);
		await expect(page).toHaveURL(url);
		await page.keyboard.press("Alt+c");
		await expect(chat(page)).toBeFocused();
	}
	await page.keyboard.type("why?");
	await page.keyboard.press("Escape");
	await expect(column(page)).toBeFocused();
	await expect(chat(page)).toHaveValue("why?");

	// The rooms, then "Add a room", which has no chat.
	await page.getByRole("navigation").getByRole("link").first().click();
	await expect(title(page, "Rooms")).toBeVisible();
	await page.keyboard.press("Alt+c");
	await expect(chat(page)).toBeFocused();
	await page.getByRole("link", { name: "Add a room" }).click();
	await expect(page).toHaveURL(/\/rooms\/new$/);
	await page.keyboard.press("Alt+c");
	await expect(chat(page)).not.toBeFocused();
	await expect(chat(page)).toHaveValue("why?");
	expect(errors).toEqual([]);
});

test("Page Down scrolls the page after Esc in the chat or in the filter, which keeps its text", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(
		"/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1&mockRegions=700&mockTicks=0",
	);
	await page.getByRole("button", { name: "All left" }).click();
	await expect(page.getByRole("heading", { name: "Region 300" })).toBeVisible();
	const top = () => column(page).evaluate((el) => el.scrollTop);
	await page.keyboard.press("Alt+c");
	await page.keyboard.press("Escape");
	await page.keyboard.press("PageDown");
	await expect.poll(top).toBeGreaterThan(100);

	// The web view's own Esc empties a search field.
	const filter = page.getByRole("main").getByRole("searchbox");
	await filter.fill("Region 3");
	await page.keyboard.press("Escape");
	await expect(filter).toHaveValue("Region 3");
	await expect(column(page)).toBeFocused();
});

test("Esc closes a select's own list first, then leaves the select", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto("/room/room-1/hints?mockRooms=1&mockActive=1&mockTicks=0");
	const slot = page.getByRole("main").getByLabel("Game", { exact: true });
	const open = () => slot.evaluate((el) => el.matches(":open"));
	await slot.focus();
	await page.keyboard.press("Alt+ArrowDown");
	await expect.poll(open).toBe(true);
	await page.keyboard.press("Escape");
	await expect.poll(open).toBe(false);
	await expect(slot).toBeFocused();
	await page.keyboard.press("Escape");
	await expect(column(page)).toBeFocused();
});

test("a shortcut that goes somewhere closes the list and goes; the others do nothing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(overview);
	await expect(chat(page)).toBeVisible();
	await page.keyboard.press("?");
	await page.keyboard.press("Alt+c");
	await page.keyboard.press("?");
	await expect(list(page)).toBeVisible();
	await expect(chat(page)).not.toBeFocused();

	await page.keyboard.press("Alt+h");
	await expect(title(page, "Hints")).toBeVisible();
	await expect(page.locator("dialog[open]")).toHaveCount(0);
	await expect(column(page)).toBeFocused();
	expect(errors).toEqual([]);
});

test("leaving the rooms by shortcut with the delete dialog open deletes nothing and gives the focus to the new page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(overview);
	await page.getByRole("navigation").getByRole("link").first().click();
	await page.getByRole("button", { name: "Delete Room 1" }).click();
	await expect(page.getByRole("dialog")).toBeVisible();
	await page.keyboard.press("Alt+h");
	await expect(title(page, "Hints")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(
		page.getByRole("button", { name: "Delete Room 1" }),
	).toBeVisible();
	await expect(page.getByRole("dialog")).toHaveCount(0);
	expect(errors).toEqual([]);
});
