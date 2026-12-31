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

/** The seeded hints, opened from the sidebar. */
async function openHints(page: Page, params = "") {
	await page.goto(`/?mockRooms=1&mockActive=1${params}`);
	await page.getByRole("link", { name: "Hints 5 to find" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/hints$/);
	await expect(page.getByRole("heading", { name: "Hints" })).toBeVisible();
}

const selected = (page: Page, label: string) =>
	page.getByLabel(label).evaluate((el: HTMLSelectElement) => {
		return el.selectedOptions[0]?.text;
	});

async function seededTable(page: Page) {
	for (const col of [
		"Receiving player",
		"Item",
		"Finding player",
		"Location",
		"Status",
	])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	const rows = hintRows(page);
	// Unfound by default; State = All shows every seeded hint.
	await expect(rows).toHaveCount(5);
	await page.getByLabel("State").selectOption({ label: "All" });
	await expect(page).toHaveURL(/\?state=all$/);
	await expect(rows).toHaveCount(7);

	// Unfound first; found rows say so in text.
	await expect(rows.nth(5).getByRole("cell").nth(4)).toHaveText("Found");
	await expect(rows.nth(6).getByRole("cell").nth(4)).toHaveText("Found");

	const mach = rows.filter({ hasText: "Mach Bike" });
	await expect(mach.getByRole("cell").nth(0)).toContainText(
		"Gravi_Emerald for you",
	);
	await expect(mach.getByRole("cell").nth(2)).not.toContainText("against");
	await expect(mach.getByRole("cell").nth(4)).toHaveText(
		"Not found · Priority",
	);

	const morph = rows.filter({ hasText: "Morph Ball" });
	await expect(morph.getByRole("cell").nth(0)).not.toContainText("for you");
	await expect(morph.getByRole("cell").nth(2)).toContainText(
		"Gravi_Emerald against you",
	);
	await expect(morph.getByRole("cell").nth(4)).toHaveText(
		"Not found · No priority",
	);

	// Between two of your slots: both marks.
	const glove = rows.filter({ hasText: "Progressive Glove" });
	await expect(glove.getByRole("cell").nth(0)).toContainText("for you");
	await expect(glove.getByRole("cell").nth(2)).toContainText("against you");

	const hook = rows.filter({ hasText: "Hookshot" });
	await expect(hook.getByRole("cell").nth(3)).toContainText(
		"Swamp Palace - Big Chest Entrance: Misery Mire",
	);
	await expect(hook.getByRole("cell").nth(4)).toHaveText(
		"Not found · Unspecified",
	);

	// Item colour from its flags (trap), with the kind for screen readers.
	const trap = rows.filter({ hasText: "Ice Trap" });
	await expect(trap.getByRole("cell").nth(1)).toContainText("Ice Trap (trap)");
	await expect(trap.getByTitle("trap", { exact: true })).toHaveClass(
		/text-danger/,
	);
	await expect(trap.getByRole("cell").nth(4)).toHaveText("Not found · Avoid");
}

test("hints page lists hints for and against your slots, live, in EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	await seededTable(page);
	await noHorizontalScroll(page);

	await tick(page);
	await expect(hintRows(page)).toHaveCount(7);

	await switchLocale(page, "fr");
	await expect(page.getByRole("heading", { name: "Indices" })).toBeVisible();
	for (const col of ["Joueur qui reçoit", "Joueur qui trouve", "Lieu", "État"])
		await expect(
			page.getByRole("columnheader", { name: col, exact: true }),
		).toBeVisible();
	await expect(
		page.getByText("pour vous", { exact: true }).first(),
	).toBeVisible();
	await expect(
		page.getByText("contre vous", { exact: true }).first(),
	).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Non trouvé · Prioritaire" }),
	).toBeVisible();
	await expect(
		page.getByRole("cell", { name: "Trouvé", exact: true }),
	).toHaveCount(2);
	await expect(page.getByText("Entrée : Misery Mire")).toBeVisible();
	for (const label of ["Emplacement", "Sens", "État"])
		await expect(page.getByLabel(label, { exact: true })).toBeVisible();
	await page.getByLabel("Sens").selectOption({ label: "Contre vous" });
	await expect(hintRows(page)).toHaveCount(3);

	await page.getByRole("link", { name: "Retour au salon" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(
		page.getByRole("link", { name: "Indices 5 à trouver" }),
	).toBeVisible();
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
	await seededTable(page);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("filters hints by slot, direction and state, kept in the URL", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	const rows = hintRows(page);
	await expect(rows).toHaveCount(5);
	expect(await selected(page, "State")).toBe("Unfound");

	await page.getByLabel("State").selectOption({ label: "All" });
	await expect(rows).toHaveCount(7);
	await page.getByLabel("Slot").selectOption("Gravi_Zelda");
	await expect(rows).toHaveCount(4);
	// Against Gravi_Zelda: only the Missile in its world, not the Progressive Glove it receives
	// from Gravi_Emerald (yours too).
	await page.getByLabel("Direction").selectOption({ label: "Against you" });
	await expect(rows).toHaveCount(1);
	await expect(rows.filter({ hasText: "Missile" })).toHaveCount(1);
	await expect(page).toHaveURL(/slot=Gravi_Zelda/);
	await expect(page).toHaveURL(/dir=against/);
	await expect(page).toHaveURL(/state=all/);

	await page.reload();
	await expect(rows).toHaveCount(1);
	expect(await selected(page, "Slot")).toBe("Gravi_Zelda");
	expect(await selected(page, "Direction")).toBe("Against you");
	expect(await selected(page, "State")).toBe("All");

	// Received by Gravi_Zelda and found: none.
	await page.getByLabel("Direction").selectOption({ label: "For you" });
	await page.getByLabel("State").selectOption({ label: "Found" });
	await expect(rows).toHaveCount(0);
	await expect(page.getByText("No hint matches these filters")).toBeVisible();

	await page.goto("/room/room-1/hints?state=bogus&dir=up&slot=Nobody");
	await expect(rows).toHaveCount(5);
	expect(await selected(page, "Slot")).toBe("All");
	expect(await selected(page, "Direction")).toBe("All");
	expect(await selected(page, "State")).toBe("Unfound");
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

type MockCall = { cmd: string; args: Record<string, unknown> };
const ipcCalls = (page: Page) =>
	page.evaluate(
		() => (window as unknown as { __mockIpcCalls: MockCall[] }).__mockIpcCalls,
	);

/** The name input: a combobox (it has a datalist), labelled "Item" or "Location" like the kind
 * radios, hence by role. */
const nameInput = (page: Page, label = "Item") =>
	page.getByRole("combobox", { name: label, exact: true });

/** The datalist's suggestions for the name input. */
const suggestions = (page: Page, label = "Item") =>
	nameInput(page, label).evaluate((el: HTMLInputElement) =>
		[...(el.list?.options ?? [])].map((o) => o.value),
	);

test("requests an item hint on the slot's own connection", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page);
	const send = page.getByRole("main").getByRole("button", { name: "Send" });
	const item = nameInput(page);
	await expect(send).toBeDisabled();

	await page.getByLabel("Hint for").selectOption("Gravi_Emerald");
	await expect(page.getByText("Hint points: 12 · Cost: 5")).toBeVisible();
	await expect.poll(() => suggestions(page)).toContain("Surf");
	expect(await suggestions(page)).not.toContain("Hookshot");
	await item.fill("Su");
	await expect(send).toBeDisabled();
	await expect(
		page.getByText("Choose an item from the list", { exact: false }),
	).toBeVisible();
	await item.fill("Surf");
	await expect(send).toBeEnabled();
	await send.click();
	await expect(
		page.getByText("Hint requested: it appears below when the server answers."),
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
	await expect(page.getByText("Hint points: 7 · Cost: 5")).toBeVisible();
	const surf = hintRows(page).filter({ hasText: "Surf" });
	await expect(surf.getByRole("cell").nth(0)).toContainText(
		"Gravi_Emerald for you",
	);
	await expect(surf.getByRole("cell").nth(4)).toContainText("Not found");

	// 2 points, cost 6: blocked before typing anything.
	await page.getByLabel("Hint for").selectOption("Gravi_Zelda");
	await expect(page.getByText("Hint points: 2 · Cost: 6")).toBeVisible();
	await expect(
		page.getByText(
			"Not enough hint points: Gravi_Zelda can't pay for a hint yet.",
		),
	).toBeVisible();
	await expect.poll(() => suggestions(page)).toContain("Hookshot");
	await item.fill("Hookshot");
	await expect(send).toBeDisabled();

	await switchLocale(page, "fr");
	await expect(
		page.getByRole("heading", { name: "Demander un indice" }),
	).toBeVisible();
	// Switching language remounts the page; pick the slot again.
	await page.getByLabel("Indice pour").selectOption("Gravi_Zelda");
	await expect(nameInput(page, "Objet")).toBeVisible();
	await expect(page.getByText("Points d'indice : 2 · Coût : 6")).toBeVisible();
	await expect(
		page.getByText("Pas assez de points d'indice", { exact: false }),
	).toBeVisible();
	await expect(
		page.getByRole("main").getByRole("button", { name: "Envoyer" }),
	).toBeDisabled();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a disconnected slot can't request a hint", async ({ page }) => {
	const errors = trackErrors(page);
	await useEnglish(page);
	await openHints(page, "&mockChatDown=1");
	const slot = page.getByLabel("Hint for");
	const emerald = slot.getByRole("option", {
		name: "Gravi_Emerald (not connected)",
	});
	await expect(emerald).toBeDisabled();
	await expect(
		page.getByRole("main").getByRole("button", { name: "Send" }),
	).toBeDisabled();
	await expect(nameInput(page)).toBeDisabled();

	// The other slot still works, and an invented name stays blocked.
	await slot.selectOption("Gravi_Zelda");
	await nameInput(page).fill("Master Sword of Mock");
	await expect(
		page.getByRole("main").getByRole("button", { name: "Send" }),
	).toBeDisabled();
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
	const send = page.getByRole("main").getByRole("button", { name: "Send" });
	const itemRadio = page.getByRole("radio", { name: "Item", exact: true });
	const locRadio = page.getByRole("radio", { name: "Location", exact: true });
	await expect(itemRadio).toBeChecked();

	await page.getByLabel("Hint for").selectOption("Gravi_Emerald");
	await expect.poll(() => suggestions(page)).toContain("Surf");
	await nameInput(page).fill("Surf");
	// Keyboard: arrow from Item to Location; the input empties and swaps its list.
	await itemRadio.focus();
	await page.keyboard.press("ArrowRight");
	await expect(locRadio).toBeChecked();
	const loc = nameInput(page, "Location");
	await expect(loc).toHaveValue("");
	await expect(page.getByText("Hint points: 12 · Cost: 5")).toBeVisible();
	await expect
		.poll(() => suggestions(page, "Location"))
		.toContain("Route 110 - Item 1");
	expect(await suggestions(page, "Location")).not.toContain("Surf");

	await loc.fill("Route 1");
	await expect(send).toBeDisabled();
	await expect(
		page.getByText("Choose a location from the list", { exact: false }),
	).toBeVisible();
	await loc.fill("Route 110 - Item 1");
	await expect(send).toBeEnabled();
	await send.click();
	await expect(
		page.getByText("Hint requested: it appears below when the server answers."),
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
	await expect(page.getByText("Hint points: 7 · Cost: 5")).toBeVisible();
	const row = hintRows(page).filter({ hasText: "Route 110 - Item 1" });
	await expect(row.getByRole("cell").nth(1)).toContainText("Energy Tank");
	await expect(row.getByRole("cell").nth(2)).toContainText(
		"Gravi_Emerald against you",
	);
	await expect(row.getByRole("cell").nth(4)).toContainText("Not found");

	// Back to Item and to Location again: empty each time; an invented name stays blocked.
	await itemRadio.check();
	await expect(nameInput(page)).toHaveValue("");
	await nameInput(page).fill("Surf");
	await locRadio.check();
	await expect(loc).toHaveValue("");
	await loc.fill("Route 999 - Nowhere");
	await expect(send).toBeDisabled();
	await noHorizontalScroll(page);

	await switchLocale(page, "fr");
	await page.getByLabel("Indice pour").selectOption("Gravi_Emerald");
	await page.getByRole("radio", { name: "Lieu", exact: true }).check();
	await expect(nameInput(page, "Lieu")).toBeVisible();
	await nameInput(page, "Lieu").fill("Route 999 - Nowhere");
	await expect(
		page.getByText("Choisissez un lieu dans la liste", { exact: false }),
	).toBeVisible();
	await expect(
		page.getByRole("main").getByRole("button", { name: "Envoyer" }),
	).toBeDisabled();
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
		await page.getByLabel("Hint for").selectOption("Gravi_Emerald");
		await expect.poll(() => suggestions(page)).toContain("Surf");
		await nameInput(page).fill("Surf");
		await page.getByRole("main").getByRole("button", { name: "Send" }).click();
		await expect(page.getByText(text)).toBeVisible();
		await expect(
			page.getByText("Hint requested", { exact: false }),
		).toHaveCount(0);
		expect(
			(await ipcCalls(page)).filter((c) => c.cmd === "request_hint"),
		).toHaveLength(1);

		await tick(page);
		await expect(page.getByText("Hint points: 12 · Cost: 5")).toBeVisible();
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
	await page.getByLabel("Indice pour").selectOption("Gravi_Emerald");
	await expect.poll(() => suggestions(page, "Objet")).toContain("Surf");
	await nameInput(page, "Objet").fill("Surf");
	await page.getByRole("main").getByRole("button", { name: "Envoyer" }).click();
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
