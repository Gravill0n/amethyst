import { expect, type Page, test } from "@playwright/test";
import { fail } from "./hold.ts";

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

const sidebar = (page: Page) =>
	page.getByRole("navigation", { name: /^(Main|Principale)$/ });
const entry = (page: Page, name: RegExp) =>
	sidebar(page).getByRole("link", { name });
const current = (page: Page) => sidebar(page).locator("[aria-current=page]");
const column = (page: Page) =>
	page.locator("[data-scroll-restoration-id=page]");

/** Nothing is wider than its place, and the window itself scrolls in no direction. */
async function fits(page: Page) {
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	const cut = await page.evaluate(() =>
		[
			document.documentElement,
			document.querySelector("nav"),
			document.querySelector("nav ul"),
			document.querySelector("[data-scroll-restoration-id=page]"),
		]
			.filter((el) => el && el.scrollWidth > el.clientWidth)
			.map((el) => el?.outerHTML.slice(0, 100)),
	);
	expect(cut).toEqual([]);
	expect(
		await page.evaluate(
			() => document.documentElement.scrollHeight <= innerHeight,
		),
	).toBe(true);
}

test("shows the room, its pages and your games, and marks the current page", async ({
	page,
}, info) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	// The strip's panel also names the game, which the page's title does in the full sidebar.
	const [emerald, zelda] =
		info.project.name === "narrow"
			? ["Alt 1 Pokemon Emerald", "Alt 2 A Link to the Past"]
			: ["5 Alt 1", "3 Alt 2"];
	const links = sidebar(page).getByRole("link");
	await expect(links).toHaveCount(6);
	const names = [
		/^Room 1 Connected, switch room$/,
		/^Room overview Alt 0$/,
		/^Hints 5 to find Alt H$/,
		new RegExp(`^Gravi_Emerald ${emerald} 0 done, 5 in logic, 24 in total$`),
		new RegExp(`^Gravi_Zelda ${zelda} 7 done, 3 in logic, 31 in total$`),
		/^Settings Ctrl ,$/,
	];
	for (const [i, name] of names.entries())
		await expect(links.nth(i)).toHaveAccessibleName(name);
	await fits(page);

	for (const [name, url] of [
		[/^Settings/, /\/settings$/],
		[/^Gravi_Zelda/, /\/slot\/Gravi_Zelda$/],
		[/^Hints/, /\/hints$/],
		[/^Room overview/, /\/room\/room-1$/],
		[/^Room 1/, /\/$/],
	] as const) {
		await entry(page, name).click();
		await expect(page).toHaveURL(url);
		await expect(current(page)).toHaveCount(1);
		await expect(current(page)).toHaveAccessibleName(name);
	}
	expect(errors).toEqual([]);
});

for (const [logic, en, fr] of [
	["Stuck", "Stuck", "Bloqué"],
	["needs_yaml", "No logic", "Aucune logique"],
	["Loading", "Loading…", "Chargement…"],
])
	test(`a game says when it is ${logic}, EN and FR`, async ({ page }) => {
		for (const [locale, text] of [
			["en", en],
			["fr", fr],
		] as const) {
			await inLocale(page, locale);
			await page.goto(
				`/?mockRooms=1&mockActive=1&mockTicks=0&mockLogic=${logic}`,
			);
			await expect(entry(page, /^Gravi_Emerald/)).toContainText(text);
			await expect(entry(page, /^Gravi_Zelda/)).toContainText("3");
			await fits(page);
		}
	});

test("a lost connection shows under the room's name", async ({ page }) => {
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockChatDown=1&mockTicks=0");
	await expect(entry(page, /^Room 1/)).toContainText("1 of 2 connected");
	// Rooms says the same, and not a green "Connected".
	await entry(page, /^Room 1/).click();
	await expect(
		page.getByRole("main").getByText("1 of 2 connected", { exact: true }),
	).toBeVisible();
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable&mockTicks=0",
	);
	await expect(entry(page, /^Room 1/)).toContainText("Not connected");
	await expect(sidebar(page).getByRole("listitem")).toHaveCount(0);
});

test("only Rooms and Settings without a connected room, and nothing on Add a room", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto("/?mockRooms=0");
	await expect(sidebar(page).getByRole("link")).toHaveText([
		"Rooms",
		"Settings Ctrl ,",
	]);
	await page.getByRole("link", { name: "Add a room" }).click();
	await expect(page).toHaveURL(/\/rooms\/new$/);
	await expect(sidebar(page)).toHaveCount(0);
	await page.goBack();
	await expect(sidebar(page)).toBeVisible();

	// Leaving the room takes its entries away at once.
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(entry(page, /^Hints/)).toBeVisible();
	await entry(page, /^Room 1/).click();
	await page.getByRole("button", { name: "Disconnect" }).click();
	await expect(sidebar(page).getByRole("link")).toHaveText([
		"Rooms",
		"Settings Ctrl ,",
	]);
});

test("with 12 games the list scrolls and Settings stays in view", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockMine=12&mockTicks=0");
	const games = sidebar(page).getByRole("listitem");
	await expect(games).toHaveCount(12);
	// In room order, whatever the overview's sort.
	await expect(games.nth(2)).toContainText("Ash");
	await expect(entry(page, /^Room 1/)).toContainText("10 sur 12 connectés");
	await fits(page);
	for (const name of [/^Room 1/, /^Réglages/])
		await expect(entry(page, name)).toBeInViewport({ ratio: 1 });
	await entry(page, /^Lucas/).click();
	await expect(current(page)).toHaveAccessibleName(/^Lucas/);
	await expect(current(page)).toBeInViewport({ ratio: 1 });
	await expect(entry(page, /^Réglages/)).toBeInViewport({ ratio: 1 });
	expect(errors).toEqual([]);
});

test("a new page starts at its top, and going back finds the old position", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(
		"/room/room-1/slot/Gravi_Emerald?mockRooms=1&mockActive=1&mockRegions=700&mockTicks=0",
	);
	const top = () => column(page).evaluate((el) => el.scrollTop);
	await page.getByRole("button", { name: "All left" }).click();
	await expect(page.getByRole("heading", { name: "Region 300" })).toBeVisible();
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	await column(page).evaluate((el) => {
		el.scrollTop = 5000;
	});
	expect(await top()).toBe(5000);

	await entry(page, /^Gravi_Zelda/).click();
	await expect(
		page.getByRole("main").getByRole("heading", { name: "Gravi_Zelda" }),
	).toBeVisible();
	expect(await top()).toBe(0);
	await entry(page, /^Hints/).click();
	await expect(page.getByRole("heading", { name: "Hints" })).toBeVisible();

	await page.goBack();
	await page.goBack();
	await expect(
		page.getByRole("main").getByRole("heading", { name: "Gravi_Emerald" }),
	).toBeVisible();
	await expect.poll(top).toBe(5000);
	expect(errors).toEqual([]);
});

test("renaming the connected room renames it in the sidebar", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await entry(page, /^Room 1/).click();
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByLabel("Room name").fill("Friday multiworld");
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(entry(page, /^Friday multiworld/)).toBeVisible();
});

/** The strip's own text for a game; the rest of the link is its full label. */
const shown = (page: Page, i: number) =>
	sidebar(page)
		.getByRole("listitem")
		.nth(i)
		.locator("a > [aria-hidden]:visible")
		.allTextContents();

test("under 1360 px the sidebar is a strip with short names and states", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.setViewportSize({ width: 1360, height: 800 });
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	const width = async () => (await sidebar(page).boundingBox())?.width;
	await expect.poll(width).toBe(248);
	await fits(page);
	expect(await shown(page, 0)).toEqual([]);

	await page.setViewportSize({ width: 1359, height: 800 });
	await expect.poll(width).toBe(72);
	await fits(page);
	expect(await shown(page, 0)).toEqual(["Emerald", "5"]);
	expect(await shown(page, 1)).toEqual(["Zelda", "3"]);
	expect(errors).toEqual([]);
});

for (const [logic, en, fr] of [
	["Stuck", "Stuck", "Bloqué"],
	["needs_yaml", "No logic", "Sans log."],
	["Loading", "…", "…"],
])
	test(`the strip says when a game is ${logic}, EN and FR`, async ({
		page,
	}) => {
		await page.setViewportSize({ width: 900, height: 600 });
		for (const [locale, text] of [
			["en", en],
			["fr", fr],
		] as const) {
			await inLocale(page, locale);
			await page.goto(
				`/?mockRooms=1&mockActive=1&mockTicks=0&mockLogic=${logic}`,
			);
			await expect(entry(page, /^Gravi_Emerald/)).toBeVisible();
			expect(await shown(page, 0)).toEqual(["Emerald", text]);
			await fits(page);
			// Whole in its place, not cut.
			const cut = await sidebar(page)
				.locator("a > [aria-hidden]:visible")
				.evaluateAll((els) =>
					els
						.filter((el) => el.scrollWidth > el.clientWidth)
						.map((el) => el.textContent),
				);
			expect(cut).toEqual([]);
		}
	});

test("the strip shows 8 games at 900×600, and the full label on focus or hover", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.setViewportSize({ width: 900, height: 600 });
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockMine=8&mockTicks=0");
	const games = sidebar(page).getByRole("listitem");
	await expect(games).toHaveCount(8);
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	for (const link of await sidebar(page).getByRole("link").all())
		await expect(link).toBeInViewport({ ratio: 1 });

	await page.goto("/?mockRooms=1&mockActive=1&mockMine=12&mockTicks=0");
	await expect(games).toHaveCount(12);
	const last = entry(page, /^Lucas/);
	await expect(last).not.toBeInViewport();
	const label = last.locator("span").first();
	await expect(label).toHaveCSS("opacity", "0");

	// By keyboard to the 12th game.
	await entry(page, /^Hints/).focus();
	for (let i = 0; i < 12; i++) await page.keyboard.press("Tab");
	await expect(last).toBeFocused();
	await expect(last).toBeInViewport({ ratio: 1 });
	await expect(entry(page, /^Settings/)).toBeInViewport({ ratio: 1 });
	await expect(label).toHaveCSS("opacity", "1");
	await expect(label).toContainText("Lucas");
	await expect(label).toContainText("Super Metroid");
	await expect(label).toContainText("3 in logic");
	// Beside its entry, whole and on top of the page.
	const place = await label.evaluate((el) => {
		const r = el.getBoundingClientRect();
		const a = el.closest("a")?.getBoundingClientRect() ?? r;
		const spot = document.elementsFromPoint(r.right - 3, r.top + 3)[0];
		return {
			left: r.left,
			whole: r.top >= 0 && r.bottom <= innerHeight && r.right <= innerWidth,
			level: Math.abs(r.top + r.height / 2 - (a.top + a.height / 2)) < 2,
			// It lets the mouse through to the page.
			through: !el.contains(spot),
		};
	});
	expect(place).toEqual({ left: 72, whole: true, level: true, through: true });
	await page.keyboard.press("Enter");
	await expect(page).toHaveURL(/\/slot\/Lucas$/);
	await expect(current(page)).toHaveAccessibleName(/^Lucas/);
	await expect(current(page)).toBeInViewport({ ratio: 1 });

	const room = entry(page, /^Room 1/);
	await room.hover();
	const text = room.getByText("10 of 12 connected, switch room");
	await expect(text.locator("..")).toHaveCSS("opacity", "1");
	expect(errors).toEqual([]);
});

test("the list of games keeps its own position when going back", async ({
	page,
}) => {
	await page.setViewportSize({ width: 900, height: 600 });
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockMine=12&mockTicks=0");
	const list = sidebar(page).getByRole("list");
	await expect(list.getByRole("listitem")).toHaveCount(12);
	const scrollTo = (top: number) =>
		list.evaluate(
			(el, top) =>
				new Promise<void>((done) => {
					el.addEventListener("scroll", () => done(), { once: true });
					el.scrollTop = top;
				}),
			top,
		);
	await scrollTo(100);
	await entry(page, /^Hints/).click();
	await expect(page).toHaveURL(/\/hints$/);
	await scrollTo(30);
	await page.goBack();
	await expect(page.getByRole("table").first()).toBeVisible();
	expect(await list.evaluate((el) => el.scrollTop)).toBe(30);
});

const back = (page: Page) => page.getByRole("banner").getByLabel("Back");
const forward = (page: Page) => page.getByRole("banner").getByLabel("Forward");
const pageTitle = (page: Page, name: string) =>
	page.getByRole("main").getByRole("heading", { name });

test("the keys and the two buttons go back and forward one page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	// The jump from the list of rooms at launch is no page to go back to.
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(back(page)).toBeDisabled();
	await expect(forward(page)).toBeDisabled();

	for (const [keys, url, name] of [
		["Alt+1", /\/slot\/Gravi_Emerald$/, /^Gravi_Emerald/],
		["Alt+h", /\/hints$/, /^Hints/],
		["Control+,", /\/settings$/, /^Settings/],
	] as const) {
		await page.keyboard.press(keys);
		await expect(page).toHaveURL(url);
		await expect(current(page)).toHaveAccessibleName(name);
	}
	await expect(back(page)).toBeEnabled();
	await expect(forward(page)).toBeDisabled();

	await page.keyboard.press("Alt+ArrowLeft");
	await expect(page).toHaveURL(/\/hints$/);
	await back(page).click();
	await expect(page).toHaveURL(/\/slot\/Gravi_Emerald$/);
	await expect(forward(page)).toBeEnabled();
	await page.keyboard.press("Alt+ArrowRight");
	await expect(page).toHaveURL(/\/hints$/);
	await forward(page).click();
	await expect(page).toHaveURL(/\/settings$/);
	await expect(forward(page)).toBeDisabled();

	// A new page after going back leaves nothing to go forward to.
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(page).toHaveURL(/\/hints$/);
	await page.keyboard.press("Alt+0");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(forward(page)).toBeDisabled();
	expect(errors).toEqual([]);
});

test("a held key goes back once, and the web view never sees Alt+Left or Alt+Right", async ({
	page,
}) => {
	await page.addInitScript(() => {
		// The app's own listener is on the window too, and was added before this one runs.
		const left: boolean[] = [];
		Object.assign(window, { left });
		window.addEventListener("keydown", (e) =>
			setTimeout(() => {
				if (e.key.startsWith("Arrow")) left.push(e.defaultPrevented);
			}),
		);
	});
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(back(page)).toBeDisabled();
	await page.keyboard.press("Alt+ArrowLeft");
	await page.keyboard.press("Alt+ArrowRight");
	await page.keyboard.press("Alt+1");
	await expect(page).toHaveURL(/\/slot\/Gravi_Emerald$/);
	await page.keyboard.press("Alt+2");
	await expect(page).toHaveURL(/\/slot\/Gravi_Zelda$/);

	await page.keyboard.down("Alt");
	for (let i = 0; i < 4; i++) {
		await page.keyboard.down("ArrowLeft");
		await expect(page).toHaveURL(/\/slot\/Gravi_Emerald$/);
	}
	await page.keyboard.up("ArrowLeft");
	await page.keyboard.up("Alt");
	await expect(back(page)).toBeEnabled();
	await expect
		.poll(() =>
			page.evaluate(() => (window as unknown as { left: boolean[] }).left),
		)
		.toEqual([true, true, true, true, true, true]);
});

test("the keys of a game or a room that isn't there do nothing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(current(page)).toHaveAccessibleName(/^Room overview/);
	for (const keys of ["Alt+3", "Alt+9"]) await page.keyboard.press(keys);
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(back(page)).toBeDisabled();

	await page.goto("/?mockRooms=0");
	await expect(entry(page, /^Rooms/)).toBeVisible();
	for (const keys of ["Alt+0", "Alt+1", "Alt+h"])
		await page.keyboard.press(keys);
	await expect(back(page)).toBeDisabled();
	await page.keyboard.press("Control+,");
	await expect(page).toHaveURL(/\/settings$/);
	expect(errors).toEqual([]);
});

test("a new page scrolls with the keyboard at once, also from the chat, which keeps its draft", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(
		"/room/room-1/hints?mockRooms=1&mockActive=1&mockRegions=700&mockLogic=no_apworld&mockTicks=0",
	);
	await expect(pageTitle(page, "Hints")).toBeVisible();
	// The first page takes the focus from nothing.
	await expect(page.locator("body")).toBeFocused();
	const chat = page.locator("#chat-input");
	await chat.fill("half a mess");
	await page.keyboard.press("Alt+1");
	await expect(pageTitle(page, "Gravi_Emerald")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await expect(column(page)).toHaveCSS("outline-style", "none");
	await page.keyboard.press("PageDown");
	await expect
		.poll(() => column(page).evaluate((el) => el.scrollTop))
		.toBeGreaterThan(100);
	await expect(chat).toHaveValue("half a mess");
});

test("a filter in the address keeps the focus where it is", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto("/room/room-1/hints?mockRooms=1&mockActive=1&mockTicks=0");
	const slot = page.getByRole("main").getByLabel("Game", { exact: true });
	await slot.focus();
	await slot.selectOption("Gravi_Zelda");
	await expect(page).toHaveURL(/slot=Gravi_Zelda/);
	await expect(slot).toBeFocused();
});

for (const [logic, brief, words] of [
	["needs_yaml", "Sans log.", "Aucune logique"],
	["Loading", "…", "Chargement…"],
])
	test(`${words} is short in the full French sidebar, and in full in the strip's panel`, async ({
		page,
	}) => {
		await page.setViewportSize({ width: 1440, height: 900 });
		await inLocale(page, "fr");
		await page.goto(
			`/?mockRooms=1&mockActive=1&mockTicks=0&mockLogic=${logic}`,
		);
		const game = entry(page, /^Gravi_Emerald/);
		await expect(game).toHaveAccessibleName(
			new RegExp(`^Gravi_Emerald ${words} Alt 1 `),
		);
		const label = game.locator("span").first();
		await expect(label.getByText(brief, { exact: true })).toBeVisible();
		await fits(page);

		await page.setViewportSize({ width: 900, height: 600 });
		await game.hover();
		await expect(label).toHaveCSS("opacity", "1");
		await expect(label.getByText(brief, { exact: true })).toBeHidden();
		// The whole name, state and keys.
		const cut = await label
			.locator("span, kbd")
			.evaluateAll((els) =>
				els
					.filter((el) => el.scrollWidth > el.clientWidth + 1)
					.map((el) => el.textContent),
			);
		expect(cut).toEqual([]);
		await expect(label.getByText(words, { exact: true })).toBeVisible();
		await expect(label.getByText("Alt 1")).toBeVisible();
	});

test("a page that can't be loaded says so, and opens once it can", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto("/rooms/new?mockRooms=1&mockActive=1&mockTicks=0");
	const restore = await fail(
		page,
		/^(list_rooms|get_overview|get_room|get_logic_setup)$/,
	);
	const open = (path: string) =>
		page.evaluate((p) => history.pushState(null, "", p), path);
	const alert = page.getByRole("alert");
	for (const [path, text] of [
		["/", "Could not load the saved rooms."],
		["/room/room-1", "Could not open the room."],
		["/room/room-1/edit", "Could not load this room."],
		["/settings", "Could not load the settings."],
		["/room/room-1/hints", "Could not open the room."],
		["/room/room-1/slot/Gravi_Emerald", "Could not open the room."],
	]) {
		await open(path);
		await expect(page).toHaveURL((u) => u.pathname === path);
		await expect(alert).toHaveText(text);
		await expect(entry(page, /^Settings/)).toBeVisible();
	}
	await restore();
	for (const path of ["/", "/room/room-1", "/room/room-1/edit", "/settings"]) {
		await open(path);
		await expect(page.getByRole("main")).toBeVisible();
		await expect(alert).toHaveCount(0);
	}
});

test("a game opens whatever is in its player's name, which is only ever text", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockNames=long");
	const name = "50%/?#<b>&x</b>";
	const main = page.getByRole("main");
	const ways = {
		overview: () => main.getByRole("link", { name, exact: true }).click(),
		sidebar: () => sidebar(page).getByRole("link", { name }).click(),
		search: async () => {
			await page.keyboard.press("Control+k");
			await page.keyboard.type(name);
			await expect(page.getByRole("option", { selected: true })).toContainText(
				name,
			);
			await page.keyboard.press("Enter");
		},
	};
	const opened = async () => {
		await expect(main.getByRole("heading", { level: 1 })).toHaveText(name);
		await expect(main.getByRole("list").first()).toContainText("7 done");
		await expect(current(page)).toHaveAccessibleName(/^50%\//);
		expect(new URL(page.url()).pathname).toBe(
			`/room/room-1/slot/${encodeURIComponent(name)}`,
		);
	};
	for (const open of Object.values(ways)) {
		await expect(page).toHaveURL(/\/room\/room-1$/);
		await open();
		await opened();
		await page.keyboard.press("Alt+0");
	}
	await page.keyboard.press("Alt+ArrowLeft");
	await opened();
	await page.reload();
	await opened();

	// The strip's panel holds a long name and a long game.
	await page.setViewportSize({ width: 900, height: 600 });
	const long = entry(page, /^Gravi_EmeraldLong/);
	await long.hover();
	const panel = long.locator("> span").first();
	await expect(panel).toHaveCSS("opacity", "1");
	expect(await panel.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
	expect(errors).toEqual([]);
});
