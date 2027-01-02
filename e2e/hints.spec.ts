import { expect, type Page, test } from "@playwright/test";
import { hold } from "./hold.ts";
import { switchLocale } from "./switch-locale.ts";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

/** English until the page switches language itself. */
async function useEnglish(page: Page) {
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
}

async function tick(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(() =>
		(window as unknown as { __mockTick: () => Promise<void> }).__mockTick(),
	);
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

/** Body rows: the header row has no cells. */
function hintRows(page: Page) {
	return page.getByRole("row").filter({ has: page.getByRole("cell") });
}
const need = (page: Page) =>
	page.getByRole("table", { name: "Items you need", exact: true });
const others = (page: Page) =>
	page.getByRole("table", { name: "Items others need from you", exact: true });

type Hint = {
	item: string;
	for: string;
	world: string;
	at: string;
	status: string;
};
/** The row that reads as this hint. Its whole text: each player is there once, in a column of their
 * own or, in a tight one, under the item and the place. */
function hintRow(page: Page, h: Hint) {
	const tight = (page.viewportSize()?.width ?? 0) < 1080;
	return hintRows(page).and(
		page.getByRole("row", {
			name: tight
				? `${h.item} for ${h.for} ${h.at} in ${h.world}'s world ${h.status}`
				: `${h.item} ${h.for} ${h.world} ${h.at} ${h.status}`,
			exact: true,
		}),
	);
}

const show = (page: Page, name: string) =>
	page
		.getByRole("group", { name: /^(Hints shown|Indices affichés)$/ })
		.getByRole("button", { name, exact: true });
const game = (page: Page) => page.getByRole("main").getByLabel(/^(Game|Jeu)$/);

/** The seeded hints, opened from the sidebar. */
async function openHints(page: Page, params = "") {
	await page.goto(`/?mockRooms=1&mockActive=1${params}`);
	await page.getByRole("link", { name: "Hints 5 to find" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/hints$/);
	await expect(page.getByRole("heading", { name: "Hints" })).toBeVisible();
}

const FOUND: Hint[] = [
	{
		item: "Acro Bike (progression)",
		for: "Gravi_Emerald",
		world: "Ash",
		at: "Brinstar - Charge Beam",
		status: "Found",
	},
	{
		item: "Missile (filler)",
		for: "Samus",
		world: "Gravi_Zelda",
		at: "Eastern Palace - Big Key Chest",
		status: "Found",
	},
];
const NEEDED: Hint[] = [
	{
		item: "Mach Bike (progression)",
		for: "Gravi_Emerald",
		world: "Link",
		at: "Route 119 - Hidden Item",
		status: "Priority",
	},
	{
		item: "Hookshot (progression)",
		for: "Gravi_Zelda",
		world: "Zelda",
		at: "Swamp Palace - Big Chest Entrance: Misery Mire",
		status: "Not set",
	},
	{
		item: "Ice Trap (trap)",
		for: "Gravi_Zelda",
		world: "Gary",
		at: "Norfair - Ice Beam",
		status: "Avoid",
	},
	// Between two of your games: once, here.
	{
		item: "Progressive Glove (progression)",
		for: "Gravi_Zelda",
		world: "Gravi_Emerald",
		at: "Rusturf Tunnel - Item 1",
		status: "Not set",
	},
];
const MORPH: Hint = {
	item: "Morph Ball (progression)",
	for: "Ash",
	world: "Gravi_Emerald",
	at: "Route 104 - Item 2",
	status: "No priority",
};

async function seededTables(page: Page) {
	// To find by default; All shows every seeded hint.
	await expect(hintRows(page)).toHaveCount(5);
	await show(page, "All").click();
	await expect(page).toHaveURL(/\?state=all$/);
	await expect(hintRows(page)).toHaveCount(7);

	await expect(need(page).getByRole("row")).toHaveCount(6);
	for (const h of [...NEEDED, FOUND[0]])
		await expect(
			need(page).getByRole("row").and(hintRow(page, h)),
		).toBeVisible();
	await expect(others(page).getByRole("row")).toHaveCount(3);
	for (const h of [MORPH, FOUND[1]])
		await expect(
			others(page).getByRole("row").and(hintRow(page, h)),
		).toBeVisible();

	// Those to find first.
	await expect(hintRows(page).nth(4)).toContainText("Acro Bike");
	await expect(hintRows(page).nth(6)).toContainText("Missile");
	// Item colour from its flags (trap), with the kind for screen readers.
	await expect(need(page).getByTitle("trap", { exact: true })).toHaveClass(
		/text-danger/,
	);
}

test("hints page lists what you need, then what others need, live, in EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	await seededTables(page);
	await noHorizontalScroll(page);

	await tick(page);
	await expect(hintRows(page)).toHaveCount(7);

	await switchLocale(page, "fr");
	await expect(
		page.getByRole("heading", { level: 1, name: "Indices" }),
	).toBeVisible();
	await expect(page.getByRole("main")).toContainText("5 à trouver");
	for (const [table, item] of [
		["Objets que vous attendez", "Vous attendez"],
		["Objets que les autres attendent de vous", "Les autres attendent"],
	])
		for (const col of [item, "Lieu", "État"])
			await expect(
				page
					.getByRole("table", { name: table, exact: true })
					.getByRole("columnheader", { name: col, exact: true }),
			).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Prioritaire", exact: true }),
	).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Trouvé", exact: true }),
	).toHaveCount(2);
	await expect(page.getByText("Entrée : Misery Mire")).toBeVisible();
	await game(page).selectOption({ label: "Tous vos jeux" });
	await show(page, "Trouvés").click();
	await expect(hintRows(page)).toHaveCount(2);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("no hints shows an empty state", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await page.goto("/?mockRooms=1&mockActive=1&mockHints=0");
	await page.getByRole("link", { name: "Hints 0 to find" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/hints$/);
	await expect(page.getByText("No hints yet")).toBeVisible();
	await expect(page.getByRole("table")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("hosted room shows the same hints", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page, "&mockWebTracker=1");
	await seededTables(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("filters hints by game and state, kept in the URL but not in the history", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	const left = (n: number) =>
		expect(page.getByText(`${n} still to find`, { exact: true })).toBeVisible();
	await expect(show(page, "To find")).toHaveAttribute("aria-pressed", "true");
	await left(5);

	await show(page, "All").click();
	await expect(hintRows(page)).toHaveCount(7);
	await game(page).selectOption("Gravi_Emerald");
	await left(3);
	// It holds the Progressive Glove, for another of your games.
	await expect(need(page).getByRole("rowheader")).toContainText([
		"Mach Bike",
		"Acro Bike",
	]);
	await expect(others(page).getByRole("rowheader")).toContainText([
		"Morph Ball",
		"Progressive Glove",
	]);
	await game(page).selectOption("Gravi_Zelda");
	await expect(need(page).getByRole("rowheader")).toHaveCount(3);
	await expect(others(page).getByRole("rowheader")).toContainText(["Missile"]);
	await expect(page).toHaveURL(/slot=Gravi_Zelda/);
	await expect(page).toHaveURL(/state=all/);

	await page.reload();
	await expect(hintRows(page)).toHaveCount(4);
	await expect(game(page)).toHaveValue("Gravi_Zelda");
	await expect(show(page, "All")).toHaveAttribute("aria-pressed", "true");

	await show(page, "Found").click();
	await expect(need(page)).toHaveCount(0);
	await expect(hintRows(page)).toHaveCount(1);
	await noHorizontalScroll(page);

	// One step back leaves the page, whatever was filtered.
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	expect(errors).toEqual([]);
});

test("an old or unknown address opens the hints to find; a filter that matches none says so", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await page.goto(
		"/room/room-1/hints?mockRooms=1&mockActive=1&mockMine=5&state=bogus&dir=against&slot=Nobody",
	);
	await expect(hintRows(page)).toHaveCount(5);
	await expect(game(page)).toHaveValue("");
	await expect(show(page, "To find")).toHaveAttribute("aria-pressed", "true");
	await expect(page).not.toHaveURL(/dir=|bogus/);

	// A game without a hint: what is empty is what you asked for, not the room.
	await game(page).selectOption("Brock");
	for (const state of ["Found", "All"]) {
		await show(page, state).click();
		await expect(
			page.getByText("No hint matches these filters", { exact: true }),
		).toBeVisible();
	}
	await expect(page.getByRole("table")).toHaveCount(0);
	expect(errors).toEqual([]);
});

type MockCall = { cmd: string; args: Record<string, unknown> };
const ipcCalls = (page: Page) =>
	page.evaluate(
		() => (window as unknown as { __mockIpcCalls: MockCall[] }).__mockIpcCalls,
	);

const form = (page: Page) =>
	page.getByRole("form", { name: /^(Request a hint|Demander un indice)$/ });
/** What the hint is about: an item or a check. */
const kind = (page: Page) => form(page).getByLabel(/^(About|Indice sur)$/);
const nameInput = (page: Page) => form(page).getByLabel(/^(Name|Nom)$/);
const sendButton = (page: Page) =>
	form(page).getByRole("button", {
		name: /^(Request hint|Demander l'indice)$/,
	});

/** The names suggested under the field for what is typed. */
const suggestions = (page: Page) =>
	form(page).getByRole("list", { name: "Suggestions" }).getByRole("button");

test("requests an item hint on the slot's own connection", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	const send = sendButton(page);
	const item = nameInput(page);
	await expect(send).toBeDisabled();

	await page.getByLabel("Request a hint for").selectOption("Gravi_Emerald");
	await expect(page.getByText("12 points, one costs 5")).toBeVisible();
	await expect(suggestions(page)).toHaveCount(0);
	await item.fill("hook");
	await expect(suggestions(page)).toHaveCount(0);
	await item.fill("Sur");
	await expect(suggestions(page)).toContainText(["Surf"]);
	await expect(send).toBeDisabled();
	await expect(
		page.getByText("Choose an item from the list", { exact: false }),
	).toBeVisible();
	// By keyboard: down to it, and Enter takes it without sending.
	await item.focus();
	await page.keyboard.press("ArrowDown");
	await expect(suggestions(page).first()).toBeFocused();
	await page.keyboard.press("ArrowUp");
	await expect(item).toBeFocused();
	await page.keyboard.press("ArrowDown");
	await page.keyboard.press("Enter");
	await expect(item).toHaveValue("Surf");
	await expect(item).toBeFocused();
	await expect(suggestions(page)).toHaveCount(0);
	expect((await ipcCalls(page)).some((c) => c.cmd === "request_hint")).toBe(
		false,
	);
	await expect(send).toBeEnabled();
	await send.click();
	await expect(
		page.getByText(
			"Hint requested: it appears in Gravi_Emerald's hints when the server answers.",
		),
	).toBeVisible();
	await expect(item).toHaveValue("");

	const calls = await ipcCalls(page);
	expect(calls.filter((c) => c.cmd === "request_hint")).toEqual([
		{
			cmd: "request_hint",
			args: { name: "Gravi_Emerald", kind: "Item", target: "Surf" },
		},
	]);
	expect(calls.some((c) => c.cmd === "send_chat")).toBe(false);

	// The server's answer arrives with the next overview.
	await tick(page);
	await expect(page.getByText("7 points, one costs 5")).toBeVisible();
	const surf = need(page).getByRole("row", { name: /^Surf / });
	await expect(surf).toContainText("Gravi_Emerald");
	await expect(surf.getByRole("cell", { name: "Not set" })).toBeVisible();

	// 2 points, cost 6: blocked before typing anything.
	await page.getByLabel("Request a hint for").selectOption("Gravi_Zelda");
	await expect(page.getByText("2 points, one costs 6")).toBeVisible();
	await expect(
		page.getByText(
			"Not enough hint points: Gravi_Zelda can't pay for a hint yet.",
		),
	).toBeVisible();
	await item.fill("hook");
	await suggestions(page).getByText("Hookshot").click();
	await expect(item).toHaveValue("Hookshot");
	await expect(send).toBeDisabled();

	await switchLocale(page, "fr");
	await expect(
		page.getByRole("form", { name: "Demander un indice" }),
	).toBeVisible();
	// Switching language remounts the page; pick the slot again.
	await page.getByLabel("Demander un indice pour").selectOption("Gravi_Zelda");
	await expect(nameInput(page)).toBeVisible();
	await expect(page.getByText("2 points, 6 par indice")).toBeVisible();
	await expect(
		page.getByText("Pas assez de points d'indice", { exact: false }),
	).toBeVisible();
	await expect(sendButton(page)).toBeDisabled();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a disconnected slot can't request a hint", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page, "&mockChatDown=1");
	const slot = page.getByLabel("Request a hint for");
	const emerald = slot.getByRole("option", {
		name: "Gravi_Emerald (not connected)",
	});
	await expect(emerald).toBeDisabled();
	await expect(sendButton(page)).toBeDisabled();
	await expect(nameInput(page)).toBeDisabled();

	// The other slot still works, and an invented name stays blocked.
	await slot.selectOption("Gravi_Zelda");
	await nameInput(page).fill("Master Sword of Mock");
	await expect(sendButton(page)).toBeDisabled();
	expect((await ipcCalls(page)).some((c) => c.cmd === "request_hint")).toBe(
		false,
	);
	expect(errors).toEqual([]);
});

test("requests a location hint on the slot's own connection", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await page.goto("/room/room-1/hints?mockRooms=1&mockActive=1");
	const send = sendButton(page);
	await expect(kind(page)).toHaveValue("Item");

	await page.getByLabel("Request a hint for").selectOption("Gravi_Emerald");
	await nameInput(page).fill("Surf");
	// Keyboard: from an item to a check; the input empties and swaps its list.
	await kind(page).focus();
	await page.keyboard.press("ArrowDown");
	await expect(kind(page)).toHaveValue("Location");
	const loc = nameInput(page);
	await expect(loc).toHaveValue("");
	await expect(page.getByText("12 points, one costs 5")).toBeVisible();

	await loc.fill("surf");
	await expect(suggestions(page)).toHaveCount(0);
	await loc.fill("Route 1");
	await expect(suggestions(page).first()).toHaveText(/^Route 1/);
	await expect(send).toBeDisabled();
	await expect(
		page.getByText("Choose a check from the list", { exact: false }),
	).toBeVisible();
	await loc.fill("Route 110 - Item 1");
	await expect(send).toBeEnabled();
	await send.click();
	await expect(
		page.getByText(
			"Hint requested: it appears in Gravi_Emerald's hints when the server answers.",
		),
	).toBeVisible();
	await expect(loc).toHaveValue("");

	const calls = await ipcCalls(page);
	expect(calls.filter((c) => c.cmd === "request_hint")).toEqual([
		{
			cmd: "request_hint",
			args: {
				name: "Gravi_Emerald",
				kind: "Location",
				target: "Route 110 - Item 1",
			},
		},
	]);
	expect(calls.some((c) => c.cmd === "send_chat")).toBe(false);

	await tick(page);
	await expect(page.getByText("7 points, one costs 5")).toBeVisible();
	const row = others(page).getByRole("row", { name: /Route 110 - Item 1/ });
	await expect(row.getByRole("rowheader")).toContainText("Energy Tank");
	await expect(row).toContainText("Gravi_Emerald");
	await expect(row.getByRole("cell", { name: "Not set" })).toBeVisible();

	// Back to an item and to a check again: empty each time; an invented name stays blocked.
	await kind(page).selectOption("An item");
	await expect(nameInput(page)).toHaveValue("");
	await nameInput(page).fill("Surf");
	await kind(page).selectOption("A check");
	await expect(loc).toHaveValue("");
	await loc.fill("Route 999 - Nowhere");
	await expect(send).toBeDisabled();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await page
		.getByLabel("Demander un indice pour")
		.selectOption("Gravi_Emerald");
	await kind(page).selectOption("Une vérification");
	await expect(nameInput(page)).toBeVisible();
	await nameInput(page).fill("Route 999 - Nowhere");
	await expect(
		page.getByText("Choisissez une vérification dans la liste", {
			exact: false,
		}),
	).toBeVisible();
	await expect(sendButton(page)).toBeDisabled();
	expect(errors).toEqual([]);
});

// Errors the backend gives after the page's own checks pass; `throw` is a failed invoke.
for (const [error, text] of [
	[
		"NotEnoughPoints",
		"Not enough hint points: Gravi_Emerald can't pay for a hint yet.",
	],
	[
		"UnknownName",
		"Choose an item from the list: this name isn't in the slot's game.",
	],
	["NotConnected", "Not sent: Gravi_Emerald isn't connected to the room."],
	["UnknownSlot", "Not sent: choose one of your slots."],
	["throw", "Not sent: Gravi_Emerald isn't connected to the room."],
]) {
	test(`a backend ${error} shows its reason and adds no hint`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await useEnglish(page);
		await openHints(page, `&mockHintError=${error}`);
		await page.getByLabel("Request a hint for").selectOption("Gravi_Emerald");
		await nameInput(page).fill("Surf");
		await sendButton(page).click();
		await expect(page.getByText(text)).toBeVisible();
		await expect(
			page.getByText("Hint requested", { exact: false }),
		).toHaveCount(0);
		expect(
			(await ipcCalls(page)).filter((c) => c.cmd === "request_hint"),
		).toHaveLength(1);

		await tick(page);
		await expect(page.getByText("12 points, one costs 5")).toBeVisible();
		await expect(hintRows(page)).toHaveCount(5);
		await expect(hintRows(page).filter({ hasText: "Surf" })).toHaveCount(0);
		expect(errors).toEqual([]);
	});
}

test("a backend error shows its reason in FR", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page, "&mockHintError=NotEnoughPoints");
	await switchLocale(page, "fr");
	await page
		.getByLabel("Demander un indice pour")
		.selectOption("Gravi_Emerald");
	await nameInput(page).fill("Surf");
	await sendButton(page).click();
	await expect(
		page.getByText(
			"Pas assez de points d'indice : Gravi_Emerald ne peut pas encore payer un indice.",
		),
	).toBeVisible();
	await expect(page.getByText("Indice demandé", { exact: false })).toHaveCount(
		0,
	);
	expect(errors).toEqual([]);
});

test("an answer that comes after you chose something else is about what was sent", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	const slot = page.getByLabel("Request a hint for");
	const name = nameInput(page);
	const note = form(page).getByRole("status");
	const sent =
		"Hint requested: it appears in Gravi_Emerald's hints when the server answers.";
	await slot.selectOption("Gravi_Emerald");
	await name.fill("Surf");
	let answer = await hold(page, "request_hint");
	await sendButton(page).click();
	await kind(page).selectOption("A check");
	await name.fill("Route 104 - Item 1");
	await answer();
	await expect(note).toContainText(sent);
	await expect(name).toHaveValue("Route 104 - Item 1");

	// Another game, which can't pay: both are said.
	answer = await hold(page, "request_hint");
	await sendButton(page).click();
	await slot.selectOption("Gravi_Zelda");
	await name.fill("Sanct");
	await answer();
	await expect(note).toContainText(sent);
	await expect(note).toContainText("Gravi_Zelda can't pay");
	await expect(name).toHaveValue("Sanct");
	expect(errors).toEqual([]);
});

test("a late refusal names the game it was for", async ({ page }) => {
	await useEnglish(page);
	await openHints(page, "&mockHintError=NotConnected");
	const slot = page.getByLabel("Request a hint for");
	await slot.selectOption("Gravi_Emerald");
	await nameInput(page).fill("Surf");
	const answer = await hold(page, "request_hint");
	await sendButton(page).click();
	await slot.selectOption("Gravi_Zelda");
	await answer();
	await expect(form(page).getByRole("status")).toContainText(
		"Not sent: Gravi_Emerald isn't connected to the room.",
	);
});
