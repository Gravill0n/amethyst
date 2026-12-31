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

const MOCK = "mockRooms=1&mockActive=1&mockTicks=0";
const EMERALD = "/room/room-1/slot/Gravi_Emerald";
const dialog = (page: Page) =>
	page.getByRole("dialog", { name: /^(Go to anything|Aller où vous voulez)$/ });
const field = (page: Page) => dialog(page).getByRole("combobox");
const option = (page: Page, name: string | RegExp) =>
	dialog(page).getByRole("option", { name });
/** The result that a screen reader hears, and that Enter opens. */
const active = (page: Page) => dialog(page).locator("[aria-selected=true]");
const title = (page: Page, name: string) =>
	page.getByRole("main").getByRole("heading", { name, exact: true });
const filter = (page: Page) => page.getByRole("main").getByRole("searchbox");
const column = (page: Page) =>
	page.locator("[data-scroll-restoration-id=page]");
const hintForm = (page: Page) =>
	page.getByRole("dialog", { name: /^Request a hint for/ });
const row = (page: Page, name: string) =>
	page.getByRole("row", { name: new RegExp(`^${name} `) });

async function calls(page: Page, cmd: string) {
	return page.evaluate(
		(cmd) =>
			(
				window as unknown as {
					__mockIpcCalls: { cmd: string; args: unknown }[];
				}
			).__mockIpcCalls
				.filter((c) => c.cmd === cmd)
				.map((c) => c.args),
		cmd,
	);
}

/** Opens it, types `query` and waits for the games. */
async function find(page: Page, query: string) {
	await page.keyboard.press("Control+k");
	await expect(field(page)).toBeFocused();
	await page.keyboard.type(query);
	await expect(dialog(page).getByRole("status")).not.toContainText("Loading");
}

test("each result opens its page as one step in the history, by keyboard only", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();

	// A check: its game's page, in the view that has it, filtered by its name.
	await find(page, "granite cave 2 emerald");
	await expect(active(page)).toHaveText(
		/Granite Cave - Item 2 ?Gravi_Emerald, in logic/,
	);
	await page.keyboard.press("Enter");
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(filter(page)).toHaveValue("Granite Cave - Item 2");
	await expect(
		page.getByRole("button", { name: "In logic", pressed: true }),
	).toBeVisible();
	await expect(column(page)).toBeFocused();

	// Another one on the page already open.
	await find(page, "safari 1 emerald");
	await page.keyboard.press("Enter");
	await expect(filter(page)).toHaveValue("Safari Zone - Item 1");
	await expect(
		page.getByRole("button", { name: "All left", pressed: true }),
	).toBeVisible();
	await expect(column(page)).toBeFocused();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(filter(page)).toHaveValue("Granite Cave - Item 2");
	await expect(
		page.getByRole("button", { name: "In logic", pressed: true }),
	).toBeVisible();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(title(page, "Room overview")).toBeVisible();

	// A done one.
	await find(page, "hidden item 3 zelda");
	await page.keyboard.press("Enter");
	await expect(title(page, "Gravi_Zelda")).toBeVisible();
	await expect(
		page.getByRole("button", { name: "Done", pressed: true }),
	).toBeVisible();
	await expect(
		page.getByRole("region", { name: "Checks" }).locator("li"),
	).toHaveCount(1);

	// Pages, a game and an action.
	for (const [query, url] of [
		["hints", /\/room-1\/hints$/],
		["settings", /\/settings$/],
		["rooms", /\/$/],
		["gravi_em", /\/slot\/Gravi_Emerald$/],
		["overview", /\/room\/room-1$/],
		["add a", /\/rooms\/new$/],
		["gravi_ze", /\/slot\/Gravi_Zelda$/],
	] as const) {
		await find(page, query);
		await page.keyboard.press("Enter");
		await expect(page).toHaveURL(url);
		await expect(dialog(page)).toBeHidden();
	}
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(page).toHaveURL(/\/rooms\/new$/);
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(title(page, "Room overview")).toBeVisible();

	await find(page, "shortcuts");
	await page.keyboard.press("Enter");
	await expect(
		page.getByRole("dialog", { name: "Keyboard shortcuts" }),
	).toBeVisible();
	await expect(dialog(page)).toBeHidden();
	expect(errors).toEqual([]);
});

test("a typed filter, the view and the open list of items are back after a step back", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`${EMERALD}?${MOCK}`);
	await page.getByRole("button", { name: "All left" }).click();
	const all = page.getByRole("region", { name: "Items received" });
	const surf = all.getByText("Surf", { exact: true }).last();
	await all.getByText("See all 7").click();
	await expect(all.locator("details")).toHaveAttribute("open");
	await filter(page).fill("route");

	await find(page, "granite 1 emerald");
	await page.keyboard.press("Enter");
	await expect(filter(page)).toHaveValue("Granite Cave - Item 1");
	await expect(all.locator("details")).not.toHaveAttribute("open");

	await page.keyboard.press("Alt+ArrowLeft");
	await expect(filter(page)).toHaveValue("route");
	await expect(
		page.getByRole("button", { name: "All left", pressed: true }),
	).toBeVisible();
	await expect(surf).toBeVisible();

	// Emptied, it stays so.
	await filter(page).fill("");
	await page.keyboard.press("Escape");
	await expect(page).not.toHaveURL(/filter=/);
	await expect(filter(page)).toHaveValue("");

	// Leaving by another shortcut while typing goes there, and nowhere else.
	await filter(page).fill("cave");
	await page.keyboard.press("Alt+h");
	await expect(title(page, "Hints")).toBeVisible();
	await expect(page).toHaveURL(/\/hints$/);
	expect(errors).toEqual([]);
});

test("a received item opens its game with all its items", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	await find(page, "potion");
	await expect(active(page)).toHaveText(/Potion ?Received in Gravi_Emerald/);
	await page.keyboard.press("Enter");
	const items = page.getByRole("region", { name: "Items received" });
	await expect(items.locator("details")).toHaveAttribute("open");
	await expect(items.getByText("×4")).toBeVisible();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(title(page, "Room overview")).toBeVisible();
	expect(errors).toEqual([]);
});

test("an item not received fills in the hint form, and only sending it sends", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	await find(page, "mach bike");
	await expect(active(page)).toHaveText(
		/Mach Bike ?Not received in Gravi_Emerald/,
	);
	// Held down, Enter repeats.
	for (let i = 0; i < 4; i++) await page.keyboard.down("Enter");
	await page.keyboard.up("Enter");
	const filled = async () => {
		await expect(hintForm(page).getByLabel("About")).toHaveValue("Item");
		await expect(hintForm(page).getByLabel("Name")).toHaveValue("Mach Bike");
		await expect(
			hintForm(page).getByRole("button", { name: "Request hint" }),
		).toBeEnabled();
	};
	await filled();
	await expect(page).toHaveURL(/Gravi_Emerald$/);

	// The same one again, from its own form.
	await find(page, "mach bike");
	await expect(hintForm(page)).toBeHidden();
	await page.keyboard.press("Enter");
	await filled();
	await page.keyboard.press("Escape");
	await expect(hintForm(page)).toBeHidden();

	await page.keyboard.press("Alt+ArrowLeft");
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(title(page, "Room overview")).toBeVisible();
	await page.keyboard.press("Alt+ArrowRight");
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(page.locator("dialog[open]")).toHaveCount(0);
	expect(await calls(page, "request_hint")).toEqual([]);

	// An address with a hint, opened then reloaded.
	await page.goto(`${EMERALD}?${MOCK}&hint=Mach+Bike`);
	await filled();
	await expect(page).not.toHaveURL(/hint=/);
	expect(await calls(page, "request_hint")).toEqual([]);
	await page.reload();
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(page.locator("dialog[open]")).toHaveCount(0);
	expect(await calls(page, "request_hint")).toEqual([]);
	expect(errors).toEqual([]);
});

test("another player: their row has the focus and is in view, also when a filter hid it", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await page.getByRole("button", { name: "Stuck" }).click();
	await expect(row(page, "Lucas")).toHaveCount(0);

	await find(page, "lucas");
	await page.keyboard.press("Enter");
	await expect(row(page, "Lucas")).toBeFocused();
	await expect(row(page, "Lucas")).toBeInViewport({ ratio: 1 });
	const pressed = page.getByRole("main").getByRole("button", { pressed: true });
	await expect(pressed).toHaveText("All");

	// The same one again adds no step, but has the focus again.
	await page.keyboard.press("Alt+c");
	await find(page, "lucas");
	await page.keyboard.press("Enter");
	await expect(row(page, "Lucas")).toBeFocused();

	// Your own filter was only set aside.
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(pressed).toHaveText("Stuck");
	await expect(row(page, "Lucas")).toHaveCount(0);

	// From another page; then a filter of yours counts again.
	await page.keyboard.press("Alt+h");
	await find(page, "lucas");
	await page.keyboard.press("Enter");
	await expect(row(page, "Lucas")).toBeFocused();
	await expect(row(page, "Lucas")).toBeInViewport({ ratio: 1 });
	await page.keyboard.press("Alt+h");
	await expect(title(page, "Hints")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(row(page, "Lucas")).toBeFocused();
	await page.getByRole("button", { name: "In logic" }).first().click();
	await expect(row(page, "Lucas")).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("the arrows go through the results, named for a screen reader, and Esc gives the focus back", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	const chat = page.locator("#chat-input");
	await chat.fill("half");
	await find(page, "surf");
	// One result: nothing to scroll.
	expect(
		await dialog(page)
			.getByRole("listbox")
			.evaluate(({ parentElement: box }) =>
				box ? box.scrollHeight - box.clientHeight : null,
			),
	).toBe(0);
	await expect(dialog(page).getByRole("listbox")).toMatchAriaSnapshot(`
    - listbox "Go to anything":
      - group "Items":
        - option /Surf Received in Gravi_Emerald/ [selected]
  `);
	await field(page).fill("");
	const heard = () =>
		field(page).evaluate((el) => {
			const id = el.getAttribute("aria-activedescendant");
			return id && document.getElementById(id)?.textContent;
		});
	const count = await option(page, /./).count();
	expect(count).toBeGreaterThan(8);
	await expect.poll(heard).toContain("Gravi_Emerald");
	await page.keyboard.press("ArrowDown");
	await expect.poll(heard).toContain("Gravi_Zelda");
	await page.keyboard.press("ArrowUp");
	await page.keyboard.press("ArrowUp");
	await expect.poll(heard).toContain("Keyboard shortcuts");
	await expect(active(page)).toBeInViewport({ ratio: 1 });
	await page.keyboard.press("ArrowDown");
	await expect.poll(heard).toContain("Gravi_Emerald");
	await expect(
		dialog(page).getByText("Your games", { exact: true }),
	).toBeInViewport({ ratio: 1 });

	await field(page).fill("zzz");
	await expect(dialog(page).getByRole("status")).toHaveText("Nothing matches");
	await expect(field(page)).toHaveAttribute("aria-expanded", "false");
	await page.keyboard.press("ArrowDown");
	await page.keyboard.press("Enter");
	await expect(dialog(page)).toBeVisible();

	await page.keyboard.press("Escape");
	await expect(dialog(page)).toBeHidden();
	await expect(chat).toBeFocused();
	await expect(chat).toHaveValue("half");

	// Opened again, it is empty, also by its keys while open. They never reach the web view.
	await page.evaluate(() =>
		window.addEventListener("keydown", (e) => {
			if (e.key === "k")
				document.body.dataset.stopped = `${document.body.dataset.stopped ?? ""}${e.defaultPrevented}`;
		}),
	);
	await page.keyboard.press("Control+k");
	await expect(field(page)).toHaveValue("");
	await page.keyboard.type("surf");
	await page.keyboard.press("Control+k");
	await expect(field(page)).toHaveValue("");
	await expect(field(page)).toBeFocused();
	await page.keyboard.press("Escape");
	await expect(chat).toBeFocused();
	expect(await page.evaluate(() => document.body.dataset.stopped)).toBe(
		"truetrue",
	);
	expect(errors).toEqual([]);
});

test("Enter during an input method's composition chooses nothing", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	await find(page, "hints");
	const enter = (init: KeyboardEventInit) =>
		field(page).evaluate(
			(el, init) =>
				el.dispatchEvent(
					new KeyboardEvent("keydown", {
						key: "Enter",
						bubbles: true,
						cancelable: true,
						...init,
					}),
				),
			init,
		);
	await enter({ isComposing: true });
	// WebKit's, after the composition.
	await enter({ keyCode: 229 } as KeyboardEventInit);
	await expect(dialog(page)).toBeVisible();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await enter({});
	await expect(page).toHaveURL(/\/hints$/);
});

test("what needs no loading works at once, and what loads later doesn't move the choice", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	await page.evaluate(() => {
		const w = window as unknown as {
			__TAURI_INTERNALS__: {
				invoke: (cmd: string, args: { name?: string }) => Promise<unknown>;
			};
			release: () => void;
		};
		const { invoke } = w.__TAURI_INTERNALS__;
		const gate = new Promise<void>((r) => {
			w.release = r;
		});
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			if (cmd === "get_slot") await gate;
			// One game that can't be read takes only its own results.
			if (cmd === "get_slot" && rest[0].name === "Gravi_Zelda") throw "gone";
			return invoke(cmd, ...rest);
		};
	});
	await page.keyboard.press("Control+k");
	await page.keyboard.type("s");
	await expect(dialog(page).getByRole("status")).toHaveText(
		"Loading checks and items…",
	);
	const chosen = option(page, "Add a room");
	await field(page).fill("a");
	while (!(await active(page).textContent())?.startsWith("Add a room"))
		await page.keyboard.press("ArrowDown");
	await page.evaluate(() =>
		(window as unknown as { release: () => void }).release(),
	);
	await expect(option(page, /Granite Cave - Item 1/)).toBeVisible();
	await expect(dialog(page).getByRole("status")).toBeEmpty();
	await expect(chosen).toHaveAttribute("aria-selected", "true");
	await expect(chosen).toBeInViewport({ ratio: 1 });
	await expect(
		dialog(page).getByText(/in Gravi_Zelda|Gravi_Zelda,/),
	).toHaveCount(0);
	await page.keyboard.press("Enter");
	await expect(page).toHaveURL(/\/rooms\/new$/);
	expect(errors).toEqual([]);
});

for (const [locale, box, hint] of [
	["en", "Go to a game, check, item or player Ctrl K", "Loading"],
	["fr", "Aller à : jeu, vérification, objet, joueur Ctrl K", "Ch"],
] as const)
	test(`the box says its key and opens the dialog, whole in the window, ${locale}`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await inLocale(page, locale);
		await page.goto(`/?${MOCK}`);
		const button = page.getByRole("button", { name: box, exact: true });
		await expect(button.getByText("Ctrl K")).toBeInViewport({ ratio: 1 });
		await page.evaluate(() => document.fonts.ready.then(() => {}));
		expect(await column(page).evaluate((el) => el.scrollWidth)).toBe(
			await column(page).evaluate((el) => el.clientWidth),
		);

		// Held down, Enter opens it and chooses nothing.
		await button.focus();
		for (let i = 0; i < 4; i++) await page.keyboard.down("Enter");
		await page.keyboard.up("Enter");
		await field(page).fill("a");
		await expect(dialog(page).getByRole("status")).not.toContainText(hint);
		await expect(dialog(page)).toBeInViewport({ ratio: 1 });
		expect(
			await dialog(page).evaluate((el) =>
				[el, ...el.querySelectorAll("*")].every(
					(e) => e.clientWidth === 0 || e.scrollWidth <= e.clientWidth + 1,
				),
			),
		).toBe(true);
		await dialog(page).getByRole("option", { name: "Ash" }).click();
		await expect(row(page, "Ash")).toBeFocused();
		expect(errors).toEqual([]);
	});

test("with no room, only pages and actions; another open dialog gives way", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=0");
	await expect(title(page, "Rooms")).toBeVisible();
	await page.keyboard.press("Control+k");
	await expect(dialog(page).getByRole("option")).toHaveText([
		/^Rooms/,
		/^Settings/,
		/^Add a room/,
		/^Keyboard shortcuts/,
	]);
	await page.keyboard.press("Escape");
	await page.keyboard.press("?");
	await page.keyboard.press("Control+k");
	await expect(page.locator("dialog[open]")).toHaveCount(1);
	await expect(field(page)).toBeFocused();
	await page.keyboard.type("settings");
	await page.keyboard.press("Enter");
	await expect(page).toHaveURL(/\/settings$/);
	expect(errors).toEqual([]);
});

test("the arrows go through checks of the same name", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	// Rust's name for every location that the game's data doesn't have.
	await page.evaluate(() => {
		type Slot = { missing: { name: string }[] };
		const tauri = (
			window as unknown as {
				__TAURI_INTERNALS__: {
					invoke: (cmd: string, ...rest: unknown[]) => Promise<Slot>;
				};
			}
		).__TAURI_INTERNALS__;
		const { invoke } = tauri;
		tauri.invoke = async (cmd, ...rest) => {
			const answer = await invoke(cmd, ...rest);
			if (cmd === "get_slot")
				for (const c of answer.missing.slice(0, 3)) c.name = "Unknown";
			return answer;
		};
	});
	await find(page, "unknown emerald");
	const options = option(page, /^Unknown/);
	await expect(options).toHaveCount(3);
	for (const i of [0, 1, 2, 0]) {
		await expect(options.nth(i)).toHaveAttribute("aria-selected", "true");
		await expect(active(page)).toHaveCount(1);
		await page.keyboard.press("ArrowDown");
	}
	const ids = await options.evaluateAll((all) => all.map((el) => el.id));
	expect(new Set(ids).size).toBe(3);
	expect(errors).toEqual([]);
});
