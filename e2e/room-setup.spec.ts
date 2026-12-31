import { expect, type Locator, type Page, test } from "@playwright/test";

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

	await expect(page).toHaveURL(/\/room\/room-\d+$/);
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
	await expect(page).toHaveURL(/\/room\/room-\d+$/);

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
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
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
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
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
	await expect(page).toHaveURL(/\/room\/room-\d+$/);
	const saved = (await mockCalls(page)).filter((c) => c.cmd === "save_room");
	expect(saved).toHaveLength(1);
	expect(saved[0].args).toMatchObject({
		input: { my_slots: ["Gravi_Emerald", "Player_290"] },
	});
	expect(errors).toEqual([]);
});
