import { expect, type Locator, type Page, test } from "@playwright/test";
import { hold } from "./hold.ts";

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

/** A paste event carrying `text`, then the text lands in the field, as a real paste does. */
async function paste(field: Locator, text: string) {
	await field.focus();
	await field.evaluate((el, t) => {
		const data = new DataTransfer();
		data.setData("text/plain", t);
		el.dispatchEvent(
			new ClipboardEvent("paste", {
				clipboardData: data,
				bubbles: true,
				cancelable: true,
			}),
		);
	}, text);
	await field.fill(text);
}

/** The page stays after adding a room, until you open it. */
async function openRoom(page: Page) {
	await expect(page).toHaveURL(/\/rooms\/new\?room=room-\d+$/);
	await page.getByRole("link", { name: "Open the room" }).click();
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
}

async function mockCalls(page: Page) {
	return page.evaluate(
		() =>
			(
				window as unknown as {
					__mockIpcCalls: { cmd: string; args: unknown }[];
				}
			).__mockIpcCalls,
	);
}

test("setup: field errors, probe errors, then save three slots", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");

	const server = page.getByLabel("Server", { exact: true });
	const password = page.getByLabel("Password (optional)");
	const slot = page.getByLabel("One of your slot names");
	const find = page.getByRole("button", { name: "Find players" });
	const slotHint =
		"The server only lists its players to someone who is in the room.";
	const step = page.locator("[aria-current=step]");

	await expect(step).toHaveText("1Find the room");

	await expect(password).toHaveAttribute("type", "password");
	await expect(password).toHaveAttribute("autocomplete", "off");

	// 1. Empty form: required errors under their fields.
	await find.click();
	await expect(server).toHaveAccessibleDescription("This field is required.");
	await expect(slot).toHaveAccessibleDescription(
		`${slotHint} This field is required.`,
	);
	await expect(server).toBeFocused();

	// 2. Port out of range, blocked client-side.
	await server.fill("localhost:99999");
	await find.click();
	await expect(server).toHaveAccessibleDescription(
		"The port must be between 1 and 65535.",
	);
	expect((await mockCalls(page)).filter((c) => c.cmd === "probe_room")).toEqual(
		[],
	);

	// 3. Wrong password.
	await server.fill("localhost:38281");
	await password.fill("wrong");
	await slot.fill("G");
	await find.click();
	await expect(password).toHaveAccessibleDescription(
		"Kept in your system keyring, never in a file. Wrong password for this room.",
	);
	await expect(password).toHaveAttribute("aria-invalid", "true");
	await expect(password).toBeFocused();
	await expect(slot).toHaveAttribute("aria-invalid", "false");
	await expect(server).toHaveValue("localhost:38281");

	// 4. Unknown slot.
	await password.fill("secret");
	await slot.fill("nobody");
	await find.click();
	await expect(slot).toHaveAccessibleDescription(
		`${slotHint} Slot not found in this room.`,
	);
	await expect(slot).toBeFocused();
	await expect(password).toHaveAttribute("aria-invalid", "false");

	// 5. Valid probe → step 2.
	await slot.fill("Gravi_Emerald");
	await find.click();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		"Pick your games",
	);
	await expect(page.getByRole("heading", { level: 1 })).toBeFocused();
	await expect(step).toHaveText("2Pick your games");
	await expect(page.getByText(/^12 players in this room\./)).toBeVisible();
	const slots = page.getByRole("table", { name: "Players in the room" });
	await expect(slots.getByRole("checkbox")).toHaveCount(12);
	await expect(
		page.getByText("Other players: one connection each."),
	).toBeVisible();
	const known = slots.getByRole("checkbox", { name: "Gravi_Emerald" });
	await expect(known).toHaveAccessibleDescription("Pokemon Emerald");
	await expect(known).toBeChecked();
	await expect(slots.getByRole("checkbox", { checked: true })).toHaveCount(1);

	const save = page.getByRole("button", { name: /^Add room/ });
	await known.uncheck();
	await expect(save).toHaveText("Add room");
	await expect(save).toBeDisabled();
	// Enter in the name sends the form too.
	await page.getByLabel("Room name (optional)").fill("Sunday run");
	await page.getByLabel("Room name (optional)").press("Enter");
	expect((await mockCalls(page)).filter((c) => c.cmd === "save_room")).toEqual(
		[],
	);
	await known.check();
	await expect(save).toHaveText("Add room with 1 game");
	await slots.getByRole("checkbox", { name: "Ash" }).check();
	await slots.getByRole("checkbox", { name: "Misty" }).check();
	await expect(save).toHaveText("Add room with 3 games");
	// Not anywhere in the page once its field is gone, nor in the address.
	expect(await page.content()).not.toContain("secret");
	expect(page.url()).not.toContain("secret");
	await save.click();

	await openRoom(page);
	const saved = (await mockCalls(page)).find((c) => c.cmd === "save_room");
	expect(saved?.args).toMatchObject({
		input: {
			name: "Sunday run",
			server: "localhost:38281",
			password: "secret",
			known_slot: "Gravi_Emerald",
			seed_name: "MOCKSEED",
			my_slots: ["Gravi_Emerald", "Ash", "Misty"],
			web_tracker: null,
			team: 0,
		},
	});

	await page.getByRole("link", { name: /switch room$/ }).click();
	const row = page.getByRole("listitem", { name: "Sunday run" });
	await expect(row).toContainText("2 of 3 connected");
	await expect(row).toContainText("3 of your games");
	await expect(
		row.getByRole("img", { name: "Password protected" }),
	).toBeVisible();

	expect(errors).toEqual([]);
});

test("setup: no keyring saves nothing, then saving without a password works", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");

	await page
		.getByLabel("Server", { exact: true })
		.fill("wss://localhost:38281");
	await page.getByLabel("Password (optional)").fill("nokeyring");
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find players" }).click();
	await page.getByRole("button", { name: "Add room with 1 game" }).click();
	await expect(page.getByRole("alert")).toContainText(
		"No system keyring available",
	);
	await expect(page).toHaveURL(/\/rooms\/new$/);

	await page.getByRole("button", { name: "Back" }).click();
	await expect(page.getByLabel("Server", { exact: true })).toHaveValue(
		"wss://localhost:38281",
	);
	await page.getByLabel("Password (optional)").fill("");
	await page.getByRole("button", { name: "Find players" }).click();
	await page.getByRole("button", { name: "Add room with 1 game" }).click();
	await openRoom(page);

	await page.getByRole("link", { name: /switch room$/ }).click();
	// Only the passwordless save landed; its name defaults to the seed.
	await expect(page.getByRole("main").getByRole("listitem")).toHaveCount(1);
	const row = page.getByRole("listitem", { name: "MOCKSEED" });
	await expect(row).toContainText("Connected");
	await expect(
		row.getByRole("img", { name: "Password protected" }),
	).toHaveCount(0);

	expect(errors).toEqual([]);
});

test("setup: room page URL errors, auto-fill and web tracker save", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");

	const url = page.getByLabel("Room page link");
	const server = page.getByLabel("Server", { exact: true });
	const slot = page.getByLabel("One of your slot names");
	const hint =
		"For rooms on archipelago.gg. It fills in the server for you. Leave it empty for a self-hosted room.";
	await expect(url).toHaveAttribute("type", "url");
	await expect(url).toHaveAccessibleDescription(hint);

	// 1. Not a URL, on blur.
	await url.fill("nope");
	await url.blur();
	await expect(url).toHaveAccessibleDescription(
		`${hint} Enter the link of a room or tracker page, for example https://archipelago.gg/room/….`,
	);
	// 2. Not found and unreachable, on paste; the other fields keep their values.
	await slot.fill("Gravi_Emerald");
	await paste(url, "https://archipelago.gg/room/notfound");
	await expect(url).toHaveAccessibleDescription(
		`${hint} No room or tracker at this address.`,
	);
	await paste(url, "https://archipelago.gg/room/offline");
	await expect(url).toHaveAccessibleDescription(
		`${hint} Could not reach the room page. Check your connection and try again.`,
	);
	await expect(slot).toHaveValue("Gravi_Emerald");
	await expect(server).toHaveValue("");

	// 3. A room page fills the server, which stays editable.
	await paste(url, "https://archipelago.gg/room/abc");
	await expect(server).toHaveValue("archipelago.gg:38282");
	await expect(server).toHaveAccessibleDescription(
		"Filled from the room page.",
	);
	await expect(url).toHaveAccessibleDescription(hint);
	await expect(server).toBeEditable();
	await page.getByRole("button", { name: "Find players" }).click();
	await expect(page.getByText("Other players: via web tracker.")).toBeVisible();
	await page.getByRole("button", { name: "Add room with 1 game" }).click();
	await openRoom(page);
	const saved = (await mockCalls(page)).find((c) => c.cmd === "save_room");
	expect(saved?.args).toMatchObject({
		input: {
			server: "archipelago.gg:38282",
			team: 0,
			web_tracker: {
				base: "https://archipelago.gg",
				room_id: "MOCKROOM",
				tracker_id: "MOCKTRACKER",
			},
		},
	});
	// All but your own.
	await expect(
		page.getByText(/ 11 other players via the web tracker /),
	).toBeVisible();

	// 4. New run: a typed server is never overwritten; a tracker page fills nothing.
	await page.goto("/rooms/new?mockRooms=0");
	await server.fill("localhost:38281");
	await paste(url, "https://archipelago.gg/room/abc");
	await expect(page.getByText("Filled from the room page.")).toHaveCount(0);
	await expect(server).toHaveValue("localhost:38281");
	await paste(url, "https://archipelago.gg/tracker/abc");
	await url.blur();
	await expect(server).toHaveValue("localhost:38281");
	await slot.fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find players" }).click();
	await expect(page.getByText("Other players: via web tracker.")).toBeVisible();
	await page.getByRole("button", { name: "Add room with 1 game" }).click();
	await openRoom(page);
	const tracker = (await mockCalls(page)).find((c) => c.cmd === "save_room");
	expect(tracker?.args).toMatchObject({
		input: {
			server: "localhost:38281",
			web_tracker: { room_id: null, tracker_id: "MOCKTRACKER" },
		},
	});

	// 5. Clearing the URL drops the tracker and the error.
	await page.goto("/rooms/new?mockRooms=0");
	await url.fill("nope");
	await url.blur();
	await expect(
		page.getByText("Enter the link of a room or tracker page"),
	).toBeVisible();
	await url.fill("");
	await expect(
		page.getByText("Enter the link of a room or tracker page"),
	).toHaveCount(0);
	await expect(url).toHaveAccessibleDescription(hint);

	expect(errors).toEqual([]);
});

test("setup: Find players waits for the link being read", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");
	const server = page.getByLabel("Server", { exact: true });
	const link = page.getByLabel("Room page link");
	const release = await hold(page, "resolve_room_page");
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	await paste(link, "https://archipelago.gg/room/abc");
	await page.getByRole("button", { name: "Find players" }).click();
	await expect(page.getByRole("button", { name: "Connecting…" })).toBeVisible();
	await expect(server).toHaveAccessibleDescription("");
	await release();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		"Pick your games",
	);
	const probes = (await mockCalls(page)).filter((c) => c.cmd === "probe_room");
	expect(probes.map((c) => c.args)).toEqual([
		{ server: "archipelago.gg:38282", password: "", slot: "Gravi_Emerald" },
	]);

	// A server typed while the link is read is yours, and stays.
	await page.goto("/rooms/new?mockRooms=0");
	const again = await hold(page, "resolve_room_page");
	await paste(link, "https://archipelago.gg/room/abc");
	await server.fill("localhost:38281");
	await again();
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find players" }).click();
	await expect(page.getByText("Other players: via web tracker.")).toBeVisible();
	await page.getByRole("button", { name: "Back" }).click();
	await expect(server).toHaveValue("localhost:38281");
	expect(errors).toEqual([]);
});

test("setup: French pass", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/rooms/new");

	const url = page.getByLabel("Lien de la page du salon");
	await url.fill("nope");
	await url.blur();
	await expect(
		page.getByText("Saisissez le lien d'une page de salon"),
	).toBeVisible();
	await paste(url, "https://archipelago.gg/room/notfound");
	await expect(
		page.getByText("Aucun salon ni suivi à cette adresse."),
	).toBeVisible();
	await paste(url, "https://archipelago.gg/room/offline");
	await expect(
		page.getByText("Impossible de joindre la page du salon."),
	).toBeVisible();
	await paste(url, "https://archipelago.gg/room/abc");
	await expect(page.getByLabel("Serveur", { exact: true })).toHaveValue(
		"archipelago.gg:38282",
	);
	await expect(page.getByText("Rempli depuis la page du salon.")).toBeVisible();
	await url.fill("");
	await page.getByLabel("Serveur", { exact: true }).fill("");

	await page.getByRole("button", { name: "Trouver les joueurs" }).click();
	await expect(
		page.getByLabel("Serveur", { exact: true }),
	).toHaveAccessibleDescription("Ce champ est obligatoire.");
	await page.getByLabel("Serveur", { exact: true }).fill("localhost:0");
	await page.getByLabel("Mot de passe (facultatif)").fill("wrong");
	await page.getByLabel("Un de vos noms d'emplacement").fill("x");
	await page.getByRole("button", { name: "Trouver les joueurs" }).click();
	await expect(
		page.getByLabel("Serveur", { exact: true }),
	).toHaveAccessibleDescription("Le port doit être compris entre 1 et 65535.");
	await page.getByLabel("Serveur", { exact: true }).fill("localhost:38281");
	await page.getByRole("button", { name: "Trouver les joueurs" }).click();
	await expect(
		page.getByLabel("Mot de passe (facultatif)"),
	).toHaveAccessibleDescription(/ Mot de passe incorrect pour ce salon\.$/);
	await page.getByLabel("Un de vos noms d'emplacement").fill("nobody");
	await page.getByLabel("Mot de passe (facultatif)").fill("");
	await page.getByRole("button", { name: "Trouver les joueurs" }).click();
	await expect(
		page.getByLabel("Un de vos noms d'emplacement"),
	).toHaveAccessibleDescription(/ Emplacement introuvable dans ce salon\.$/);
	await page.getByLabel("Un de vos noms d'emplacement").fill("Gravi_Emerald");
	await page.getByLabel("Mot de passe (facultatif)").fill("nokeyring");
	await page.getByRole("button", { name: "Trouver les joueurs" }).click();
	await expect(
		page.getByRole("table", { name: "Joueurs du salon" }),
	).toBeVisible();
	await expect(
		page.getByText("Autres joueurs : une connexion chacun."),
	).toBeVisible();
	await page
		.getByRole("button", { name: "Ajouter le salon avec 1 jeu" })
		.click();
	await expect(page.getByRole("alert")).toContainText(
		"Aucun trousseau système disponible",
	);

	const text = (await page.locator("body").textContent()) ?? "";
	for (const word of [
		"Tick",
		"Follow",
		"Pick",
		"Player",
		"Add",
		"Back",
		"slots",
		"keyring",
		"Room name",
		"Other players",
	])
		expect(text).not.toContain(word);

	expect(errors).toEqual([]);
});

test("setup: Back keeps the fields, and Cancel and Alt+Left leave with the chat's draft kept", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	const draft = page.locator("#chat-input");
	await draft.fill("half a mess");
	await page.getByRole("link", { name: /switch room$/ }).click();
	const add = page.getByRole("link", { name: "Add a room" });
	await add.click();
	await expect(page.getByRole("navigation")).toHaveCount(0);
	await expect(draft).toBeHidden();

	const server = page.getByLabel("Server", { exact: true });
	const password = page.getByLabel("Password (optional)");
	const slot = page.getByLabel("One of your slot names");
	await server.fill("localhost:38281");
	await password.fill("secret");
	await slot.fill("Gravi_Emerald");
	await slot.press("Enter");
	await page.getByRole("button", { name: "Back" }).click();
	const title = page.getByRole("heading", { level: 1 });
	await expect(title).toHaveText("Add a room");
	await expect(title).toBeFocused();
	await expect(server).toHaveValue("localhost:38281");
	await expect(password).toHaveValue("secret");
	await expect(slot).toHaveValue("Gravi_Emerald");

	const rooms = page.getByRole("heading", { level: 1, name: "Rooms" });
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(rooms).toBeVisible();
	await expect(draft).toHaveValue("half a mess");

	// The two steps are one page: from the second, too, Alt+Left leaves it.
	await add.click();
	await server.fill("localhost:38281");
	await slot.fill("Gravi_Emerald");
	await slot.press("Enter");
	await expect(title).toHaveText("Pick your games");
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(rooms).toBeVisible();
	await expect(draft).toHaveValue("half a mess");
	expect((await mockCalls(page)).filter((c) => c.cmd === "save_room")).toEqual(
		[],
	);

	// Opened first, it has no page to go back to.
	await page.goto("/rooms/new");
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(page).toHaveURL(/\/$/);
	expect(errors).toEqual([]);
});

test("setup: a room of 312 players has a filter, and its buttons stay in view", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new?mockPlayers=300");
	await page.getByLabel("Server", { exact: true }).fill("localhost:38281");
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find players" }).click();

	const boxes = page.getByRole("checkbox");
	const save = page.getByRole("button", { name: /^Add room/ });
	await expect(boxes).toHaveCount(312);
	await expect(save).toBeInViewport({ ratio: 1 });

	// A box reached by keyboard isn't under the buttons.
	const covered = () =>
		page.evaluate(() => {
			const box = document.activeElement as HTMLElement;
			const { x, y, width, height } = box.getBoundingClientRect();
			return document.elementFromPoint(x + width / 2, y + height - 1) !== box;
		});
	await boxes.first().focus();
	for (let i = 0; i < 25; i++) {
		await page.keyboard.press("Tab");
		expect(await covered()).toBe(false);
	}

	// Enter in the filter sends nothing; a box it hides stays ticked.
	const filter = page.getByLabel("Filter players and games");
	await filter.fill("PLAYER_29");
	await expect(boxes).toHaveCount(11);
	await filter.press("Enter");
	await page.getByRole("checkbox", { name: "Player_290" }).check();
	await filter.fill("nobody");
	await expect(page.getByRole("status")).toHaveText(
		"No player or game matches this filter",
	);
	await expect(save).toHaveText("Add room with 2 games");
	await save.click();
	await openRoom(page);
	const saved = (await mockCalls(page)).filter((c) => c.cmd === "save_room");
	expect(saved).toHaveLength(1);
	expect(saved[0].args).toMatchObject({
		input: { my_slots: ["Gravi_Emerald", "Player_290"] },
	});
	expect(errors).toEqual([]);
});

/** Adds a room with `games` from the form, up to the click on "Add room". */
async function pickGames(page: Page, games: string[]) {
	await page.getByLabel("Server", { exact: true }).fill("localhost:38281");
	await page.getByLabel("One of your slot names").fill(games[0]);
	await page.getByRole("button", { name: "Find players" }).click();
	for (const name of games.slice(1))
		await page.getByRole("checkbox", { name }).check();
}
const add = (page: Page) => page.getByRole("button", { name: /^Add room/ });
const tick = (page: Page) =>
	page.evaluate(() =>
		(window as unknown as { __mockTick(): Promise<void> }).__mockTick(),
	);
const saves = async (page: Page) =>
	(await mockCalls(page)).filter((c) => c.cmd === "save_room").length;

test("added room: each game's logic loads, and a missing YAML can be chosen", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/rooms/new?mockPlayers=300&mockLogic=needs_yaml&mockTicks=0",
	);
	// Slot 8's connection is refused.
	await page.getByLabel("Server", { exact: true }).fill("localhost:38281");
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	await page.getByRole("button", { name: "Find players" }).click();
	await expect(page.getByRole("columnheader", { name: "Logic" })).toHaveCount(
		0,
	);
	const boxes = page.getByRole("checkbox");
	await boxes.nth(1).check();
	await boxes.nth(7).check();
	await add(page).click();

	const title = page.getByRole("heading", { level: 1 });
	await expect(title).toHaveText("Room added");
	await expect(title).toBeFocused();
	await expect(page.locator("[aria-current=step]")).toHaveText(
		"2Pick your games",
	);
	const rows = page.getByRole("table", { name: "Your games" }).getByRole("row");
	const status = page.getByRole("status");
	const open = page.getByRole("link", { name: "Open the room" });
	// Yours only, and nothing left to change.
	await expect(rows).toHaveCount(4);
	await expect(boxes).toHaveCount(0);
	await expect(page.getByRole("textbox")).toHaveCount(0);
	await expect(page.getByRole("button", { name: "Back" })).toHaveCount(0);
	await expect(rows.nth(1)).toContainText("Loading…");
	await expect(rows.nth(2)).toContainText("Loading…");
	await expect(rows.nth(3)).toContainText("Refused: InvalidSlot");
	await expect(status).toContainText("You can open the room at any time.");
	await expect(open).toBeVisible();

	await tick(page);
	await expect(rows.nth(1)).toContainText("This slot's YAML is needed");
	await expect(rows.nth(2)).toContainText("Loading…");
	await tick(page);
	await expect(rows.nth(2)).toContainText("Ready");
	await expect(status).toHaveText("Logic ready: 1 of 3.");

	// A refused file says why; the right one loads the logic.
	const choose = page.getByRole("button", { name: "Choose the YAML" });
	await expect(choose).toHaveAccessibleDescription("Gravi_Emerald");
	await choose.click();
	await expect(page.getByRole("alert")).toContainText(
		"This file has this slot's name, but for another game. Nothing has changed.",
	);
	await choose.click();
	await expect(rows.nth(1)).toContainText("Loading…");
	await expect(choose).toHaveCount(0);
	expect(await page.evaluate(() => document.activeElement?.textContent)).toBe(
		"Loading…",
	);
	await tick(page);
	await expect(rows.nth(1)).toContainText("Ready");
	await expect(status).toHaveText("Logic ready: 2 of 3.");

	await open.click();
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
	expect(await saves(page)).toBe(1);
	expect(errors).toEqual([]);
});

test("added room: a missing set-up is said once, with the settings' link", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/rooms/new?mockLogic=not_set_up&mockTicks=0");
	await pickGames(page, ["Gravi_Emerald", "Gravi_Zelda"]);
	await add(page).click();
	await tick(page);
	await tick(page);
	await expect(page.getByText("Logic isn't set up")).toHaveCount(2);
	await expect(page.getByRole("alert")).toHaveCount(1);
	await page.getByRole("link", { name: "Open the settings" }).click();
	await expect(page).toHaveURL(/\/settings$/);
	// Back opens the room: the form is over.
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
	await expect(
		page.getByRole("link", { name: "Gravi_Zelda" }).first(),
	).toBeVisible();
});

test("added room: one save, whatever you do next", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockTicks=0");
	const path = () => page.evaluate(() => location.pathname);
	const rooms = page.getByRole("heading", { level: 1, name: "Rooms" });
	const title = page.getByRole("heading", { level: 1 });
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	await add(page).dblclick();
	await expect(title).toHaveText("Room added");
	await page.keyboard.press("Enter");
	expect(await path()).toBe("/rooms/new");
	expect(await saves(page)).toBe(1);

	// Left by Back, then Forward: the room, never the form.
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(rooms).toBeVisible();
	await expect(page.getByRole("main").getByRole("listitem")).toHaveCount(2);
	await page.keyboard.press("Alt+ArrowRight");
	await expect.poll(path).toBe("/room/room-2");
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(rooms).toBeVisible();

	// Opened, it takes the form's place in the history.
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	await page.getByLabel("Room name (optional)").press("Enter");
	await openRoom(page);
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(rooms).toBeVisible();
	expect(await saves(page)).toBe(2);

	// Left for a game with Ctrl+K: Back gives the room, then the page before the form.
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	await add(page).click();
	await expect(title).toHaveText("Room added");
	await page.keyboard.press("Control+k");
	await page.getByRole("combobox").fill("Gravi_Emerald");
	await page
		.getByRole("option", { name: /Gravi_Emerald/ })
		.first()
		.click();
	await expect.poll(path).toBe("/room/room-4/slot/Gravi_Emerald");
	await page.keyboard.press("Alt+ArrowLeft");
	await expect.poll(path).toBe("/room/room-4");
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(rooms).toBeVisible();

	// Another one from the finished page starts empty.
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	await add(page).click();
	await expect(title).toHaveText("Room added");
	await page.keyboard.press("Control+k");
	await page.getByRole("combobox").fill("Add a room");
	await page.keyboard.press("Enter");
	await expect(title).toHaveText("Add a room");
	await expect(page.getByLabel("Server", { exact: true })).toHaveValue("");
	await pickGames(page, ["Gravi_Emerald"]);
	await add(page).click();
	await expect(title).toHaveText("Room added");
	expect(await saves(page)).toBe(5);

	await page.reload();
	await expect.poll(path).toBe("/room/room-6");
	expect(await saves(page)).toBe(0);
	expect(errors).toEqual([]);
});

test("added room: leaving while it is saved keeps you where you went", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockTicks=0");
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	// The save answers only when told to.
	await page.evaluate(() => {
		const w = window as unknown as {
			__TAURI_INTERNALS__: {
				invoke: (cmd: string, ...rest: unknown[]) => Promise<unknown>;
			};
			__save: () => void;
		};
		const { invoke } = w.__TAURI_INTERNALS__;
		const told = new Promise<void>((resolve) => {
			w.__save = resolve;
		});
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			if (cmd === "save_room") await told;
			return invoke(cmd, ...rest);
		};
	});
	await add(page).dblclick();
	await expect(page.getByRole("button", { name: "Saving…" })).toBeVisible();
	await page.keyboard.press("Alt+ArrowLeft");
	const items = page.getByRole("main").getByRole("listitem");
	await expect(items).toHaveCount(1);
	await page.evaluate(() => (window as unknown as { __save(): void }).__save());
	await expect(items).toHaveCount(2);
	expect(await page.evaluate(() => location.pathname)).toBe("/");
	expect(await saves(page)).toBe(1);
});

test("added room: another room's logic is never shown", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockTicks=0");
	await page.getByRole("link", { name: "Add a room" }).click();
	await pickGames(page, ["Gravi_Emerald"]);
	// Room 1, with the same games, is connected instead as soon as the new one is saved.
	await page.evaluate(() => {
		const w = window as unknown as {
			__TAURI_INTERNALS__: {
				invoke: (cmd: string, ...rest: unknown[]) => Promise<unknown>;
			};
		};
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			const res = await invoke(cmd, ...rest);
			if (cmd === "save_room") await invoke("activate_room", { id: "room-1" });
			return res;
		};
	});
	await add(page).click();
	await expect(page.getByRole("status")).toHaveText(
		"This room isn't connected",
	);
	await tick(page);
	const row = page.getByRole("row", { name: /Gravi_Emerald/ });
	await expect(row).toContainText("Not connected");
	await openRoom(page);
	await expect(
		page.getByRole("heading", { name: "This room isn't connected" }),
	).toBeVisible();
});

test("added room: a double click on Add doesn't also open the room", async ({
	page,
}) => {
	await useLocale(page, "en");
	// With many games, both buttons are at the bottom of the window.
	await page.setViewportSize({ width: 900, height: 600 });
	await page.goto("/rooms/new?mockTicks=0");
	await pickGames(page, ["Gravi_Emerald"]);
	for (const box of await page.getByRole("checkbox").all()) await box.check();
	const box = await add(page).boundingBox();
	if (!box) throw new Error("no button");
	await page.mouse.move(box.x + 20, box.y + 20);
	await page.mouse.down();
	await page.mouse.up();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		"Room added",
	);
	const open = page.getByRole("link", { name: "Open the room" });
	expect(await open.evaluate((el) => el.matches(":hover"))).toBe(true);
	await page.mouse.down({ clickCount: 2 });
	await page.mouse.up({ clickCount: 2 });
	await expect(page).toHaveURL(/\/rooms\/new\?room=room-\d+$/);
	await openRoom(page);
});

test("setup: a link that can't be read stops Find players on its field", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/rooms/new");
	const url = page.getByLabel("Room page link");
	const find = page.getByRole("button", { name: "Find players" });
	const probes = async () =>
		(await mockCalls(page)).filter((c) => c.cmd === "probe_room").length;
	await page.getByLabel("Server", { exact: true }).fill("localhost:38281");
	await page.getByLabel("One of your slot names").fill("Gravi_Emerald");
	for (const [link, error] of [
		["notfound", /No room or tracker at this address\.$/],
		["offline", /.+/],
	] as const) {
		await url.fill(`https://archipelago.gg/room/${link}`);
		// Enter there, then the button.
		await url.press("Enter");
		await expect(url).toHaveAttribute("aria-invalid", "true");
		await expect(url).toHaveAccessibleDescription(error);
		await find.click();
		await expect(url).toBeFocused();
		await expect(find).toHaveAttribute("aria-disabled", "false");
		await expect(url).toHaveAttribute("aria-invalid", "true");
	}
	expect(await probes()).toBe(0);

	const pick = page.getByRole("heading", { name: "Pick your games" });
	await url.fill("https://archipelago.gg/room/MOCKROOM");
	await url.press("Enter");
	await expect(pick).toBeVisible();
	await page.getByRole("button", { name: "Back", exact: true }).last().click();
	await url.fill("https://archipelago.gg/room/notfound");
	await url.press("Enter");
	await expect(url).toHaveAttribute("aria-invalid", "true");
	await url.fill("");
	await find.click();
	await expect(pick).toBeVisible();
	expect(await probes()).toBe(2);
	expect(errors).toEqual([]);
});
