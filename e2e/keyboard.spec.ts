import {
	type ElementHandle,
	expect,
	type Locator,
	type Page,
	test,
} from "@playwright/test";
import { hold } from "./hold.ts";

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

const MOCK = "mockRooms=2&mockActive=1&mockTicks=0";
const EMERALD = "/room/room-1/slot/Gravi_Emerald";
const main = (page: Page) => page.getByRole("main");
const button = (page: Page, name: string | RegExp) =>
	main(page).getByRole("button", { name, exact: true });
const link = (page: Page, name: string | RegExp) =>
	main(page).getByRole("link", { name, exact: true });
const title = (page: Page, name: string | RegExp) =>
	main(page).getByRole("heading", { level: 1, name });
const chat = (page: Page) => page.locator("#chat-input");
const column = (page: Page) =>
	page.locator("[data-scroll-restoration-id=page]");

/** Fails unless something has the focus, shows it, and is in view with nothing over it. Gives
 * whether it is `target`. */
async function focusShows(page: Page, target?: ElementHandle) {
	const { wrong, there } = await page.evaluate((target) => {
		const el = document.activeElement;
		const is = (wrong: string | null) => ({ wrong, there: el === target });
		if (!el || el === document.body) return is("nothing has the focus");
		const what = el.outerHTML.slice(0, 150);
		// A field in a box: the box has the ring. In "Go to anything", the caret of its only field.
		const drawn = [el, el.closest("label")].some(
			(e) => e && getComputedStyle(e).outlineStyle !== "none",
		);
		if (!drawn && el.role !== "combobox") return is(`no ring: ${what}`);
		const r = el.getBoundingClientRect();
		const top = document.elementFromPoint(
			r.left + r.width / 2,
			r.top + r.height / 2,
		);
		if (!top || !(el.contains(top) || top.contains(el)))
			return is(`out of view or covered: ${what}`);
		return is(null);
	}, target);
	expect(wrong).toBeNull();
	return there;
}

/** Presses Tab until `target` has the focus, which has to show at each stop. */
async function tabTo(page: Page, target: Locator, key = "Tab") {
	await expect(target).toBeVisible();
	const element = (await target.elementHandle()) ?? undefined;
	for (let i = 0; i < 60; i++) {
		await page.keyboard.press(key);
		if (await focusShows(page, element)) return;
	}
	throw new Error(`${key} never reaches ${target}`);
}

/** Tab to `target`, then the key that uses it. */
async function use(page: Page, target: Locator, key = "Enter") {
	await tabTo(page, target);
	await page.keyboard.press(key);
}

test("the overview, a game and its hint form", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockPortChanged=1`);

	await use(page, button(page, "Stuck"));
	await expect(button(page, "Stuck")).toHaveAttribute("aria-pressed", "true");
	await tabTo(page, button(page, "All"), "Shift+Tab");
	await page.keyboard.press("Space");
	// The button goes with the notice.
	await use(page, button(page, "Dismiss"));
	await expect(button(page, "Dismiss")).toHaveCount(0);
	await expect(main(page)).toBeFocused();
	await use(page, link(page, "Gravi_Emerald"));

	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(column(page)).toBeFocused();
	const request = button(page, "Request a hint");
	await use(page, request);
	const form = page.getByRole("dialog", { name: /^Request a hint for/ });
	await expect(form.getByLabel("Name")).toBeFocused();
	await page.keyboard.type("Surf");
	await tabTo(page, form.getByRole("button", { name: "Request hint" }));
	await page.keyboard.press("Enter");
	await expect(form.getByRole("status")).toHaveText(/^Hint requested/);
	await focusShows(page);
	await page.keyboard.press("Escape");
	await expect(form).toBeHidden();
	await expect(request).toBeFocused();

	const mute = button(page, "Silence notifications");
	await use(page, mute, "Space");
	await expect(mute).toHaveAttribute("aria-pressed", "true");
	await use(page, button(page, "All left"));
	const region = main(page).locator("summary", { hasText: "Meteor Falls" });
	const bulb = button(page, "Request a hint for Meteor Falls - Item 1");
	await expect(bulb).toBeVisible();
	await use(page, region);
	await expect(bulb).toHaveCount(0);
	await page.keyboard.press("Enter");
	await use(page, bulb);
	await expect(form).toBeVisible();
	await tabTo(page, form.getByRole("button", { name: "Close" }));
	await page.keyboard.press("Enter");
	await expect(bulb).toBeFocused();
	await tabTo(page, button(page, "Items received 7"), "Shift+Tab");
	await page.keyboard.press("Enter");
	await expect(main(page).getByText("Stone Badge")).toBeVisible();
	await focusShows(page);
	expect(errors).toEqual([]);
});

test("a game without logic", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`${EMERALD}?${MOCK}&mockLogic=needs_yaml`);
	// Refused, then taken.
	const yaml = button(page, "Choose the YAML");
	await use(page, yaml);
	await expect(main(page).getByRole("alert")).toBeVisible();
	await expect(yaml).toBeFocused();
	await page.keyboard.press("Enter");
	await expect(yaml).toHaveCount(0);
	await focusShows(page);
	expect(errors).toEqual([]);
});

test("the hints, the settings and their dialogs", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	await tabTo(
		page,
		page.getByRole("navigation").getByRole("link", { name: /^Hints/ }),
	);
	await page.keyboard.press("Enter");
	await expect(title(page, "Hints")).toBeVisible();
	await tabTo(page, main(page).getByLabel("Game", { exact: true }));
	await page.keyboard.type("Gravi_Z");
	await expect(page).toHaveURL(/slot=Gravi_Zelda/);
	await use(page, button(page, "Found"));
	await expect(page).toHaveURL(/state=found/);
	const form = main(page).getByRole("form", { name: "Request a hint" });
	await tabTo(page, form.getByLabel("Request a hint for"));
	await page.keyboard.type("Gravi_E");
	await tabTo(page, form.getByLabel("Name"));
	await page.keyboard.type("Surf");
	await page.keyboard.press("Enter");
	await expect(form.getByRole("status")).toHaveText(/^Hint requested/);
	await focusShows(page);

	await tabTo(
		page,
		page.getByRole("navigation").getByRole("link", { name: /^Settings/ }),
		"Shift+Tab",
	);
	await page.keyboard.press("Enter");
	await expect(title(page, "Settings")).toBeVisible();
	await use(page, button(page, "Check again"));
	const goals = main(page).getByLabel("A player reached their goal");
	await use(page, goals, "Space");
	await expect(goals).not.toBeChecked();
	await tabTo(page, main(page).getByRole("combobox", { name: "Language" }));
	const show = button(page, "Show shortcuts");
	await use(page, show);
	const list = page.getByRole("dialog", { name: "Keyboard shortcuts" });
	await expect(list).toBeVisible();
	await focusShows(page);
	await page.keyboard.press("Enter");
	await expect(list).toBeHidden();
	await expect(show).toBeFocused();

	const box = page.getByRole("button", { name: /^Go to a game/ });
	await tabTo(page, box, "Shift+Tab");
	await page.keyboard.press("Enter");
	const jump = page.getByRole("dialog", { name: "Go to anything" });
	await expect(jump.getByRole("combobox")).toBeFocused();
	await use(page, jump.getByRole("button", { name: /All shortcuts$/ }));
	await expect(list).toBeVisible();
	await page.keyboard.press("Escape");
	await expect(list).toBeHidden();
	await expect(box).toBeFocused();
	expect(errors).toEqual([]);
});

test("the notifications", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=4`);
	await expect(title(page, "Room overview")).toBeVisible();
	const bell = page.getByRole("button", { name: /^Notifications/ });
	await use(page, bell);
	const panel = page.getByRole("dialog", { name: "Notifications" });
	await focusShows(page);
	await tabTo(page, panel.getByRole("link", { name: /Kirby/ }));
	await tabTo(page, panel.getByRole("button", { name: /^Close/ }), "Shift+Tab");
	await page.keyboard.press("Enter");
	await expect(panel).toBeHidden();
	await expect(bell).toBeFocused();

	await page.keyboard.press("Enter");
	const all = panel.getByRole("button", { name: "Mark all as read" });
	await tabTo(page, all, "Shift+Tab");
	await page.keyboard.press("Space");
	await expect(all).toBeDisabled();
	await focusShows(page);
	await use(page, panel.getByRole("link", { name: /^Gravi_Zelda/ }));
	await expect(title(page, "Gravi_Zelda")).toBeVisible();
	await expect(column(page)).toBeFocused();
	expect(errors).toEqual([]);
});

test("a room: added, edited, deleted, left and connected again", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(title(page, "Room overview")).toBeVisible();
	const rooms = page.getByRole("navigation").getByRole("link").first();
	await tabTo(page, rooms);
	await page.keyboard.press("Enter");
	await use(page, link(page, "Add a room"));

	await tabTo(page, main(page).getByLabel("Server", { exact: true }));
	await page.keyboard.type("localhost:38281");
	await tabTo(page, main(page).getByLabel("One of your slot names"));
	await page.keyboard.type("Gravi_Emerald");
	await use(page, button(page, "Find players"));
	await expect(title(page, "Pick your games")).toBeFocused();
	const zelda = main(page).getByRole("checkbox", { name: "Gravi_Zelda" });
	await use(page, zelda, "Space");
	await expect(zelda).toBeChecked();
	await use(page, button(page, /^Add room/));
	await expect(title(page, "Room added")).toBeFocused();
	await use(page, link(page, "Open the room"));
	await expect(title(page, "Room overview")).toBeVisible();
	await expect(column(page)).toBeFocused();

	await tabTo(page, rooms, "Shift+Tab");
	await page.keyboard.press("Enter");
	await use(page, link(page, "Edit Room 2"));
	const name = main(page).getByLabel("Room name");
	await tabTo(page, name);
	await page.keyboard.press("Control+a");
	await page.keyboard.type("Friday");
	await use(page, button(page, "Save changes"));
	await expect(title(page, "Rooms")).toBeVisible();
	await expect(column(page)).toBeFocused();

	const dialog = page.getByRole("dialog", { name: /^Delete / });
	const remove = button(page, "Delete Room 1");
	await use(page, remove);
	await expect(dialog).toBeVisible();
	await focusShows(page);
	await page.keyboard.press("Escape");
	await expect(remove).toBeFocused();
	await tabTo(page, link(page, "Edit Room 1"), "Shift+Tab");
	await use(page, remove);
	await tabTo(page, dialog.getByRole("button", { name: "Delete" }));
	await page.keyboard.press("Enter");
	await expect(remove).toHaveCount(0);
	await expect(main(page)).toBeFocused();

	await use(page, link(page, "Edit Friday"));
	await use(page, button(page, "Delete room"));
	await tabTo(page, dialog.getByRole("button", { name: "Delete" }));
	await page.keyboard.press("Enter");
	await expect(title(page, "Rooms")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await page.keyboard.press("Alt+ArrowLeft");
	await expect(title(page, "This room no longer exists")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await use(page, link(page, "Back to rooms"));
	await expect(title(page, "Rooms")).toBeVisible();

	// The room added above is the only one left, and connected.
	await use(page, link(page, /^Open /));
	await expect(title(page, "Room overview")).toBeVisible();
	await page.keyboard.press("Alt+ArrowLeft");
	await use(page, button(page, "Disconnect"));
	await expect(button(page, /^Connect /)).toBeFocused();
	await page.keyboard.press("Alt+ArrowRight");
	await expect(title(page, "This room isn't connected")).toBeVisible();
	await use(page, button(page, "Connect"));
	await expect(title(page, "Room overview")).toBeVisible();
	await expect(column(page)).toBeFocused();
	expect(errors).toEqual([]);
});

test("the chat keeps the focus while it sends, and while its game is disconnected", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}`);
	await expect(chat(page)).toBeVisible();
	await page.keyboard.press("Alt+c");
	await page.keyboard.type("hello");
	const send = page.getByRole("button", { name: "Send", exact: true });
	const answer = await hold(page, "send_chat");
	await use(page, send);
	await expect(send).toBeDisabled();
	await focusShows(page);
	await answer();
	await expect(chat(page)).toHaveValue("");
	await expect(send).toBeFocused();

	await tabTo(page, chat(page), "Shift+Tab");
	await page.keyboard.type("is it");
	await page.evaluate(async () => {
		type Overview = { slots: { state: unknown }[] };
		const { invoke } = (
			window as unknown as {
				__TAURI_INTERNALS__: {
					invoke: (cmd: string, args?: object) => Promise<Overview>;
				};
			}
		).__TAURI_INTERNALS__;
		const payload = await invoke("get_overview");
		payload.slots[0].state = { kind: "Connecting" };
		await invoke("plugin:event|emit", { event: "overview", payload });
	});
	await expect(send).toBeDisabled();
	// Not typed on the page, where ? opens the list of shortcuts.
	await page.keyboard.type(" you?");
	await page.keyboard.press("Enter");
	await expect(page.locator("dialog[open]")).toHaveCount(0);
	await expect(chat(page)).toBeFocused();
	await expect(chat(page)).toHaveValue("is it");
	await page.evaluate(() =>
		(window as unknown as { __mockTick: () => void }).__mockTick(),
	);
	await expect(send).toBeEnabled();
	await page.keyboard.type(" you?");
	await expect(chat(page)).toHaveValue("is it you?");
});

const ALT = 1;
const CTRL = 2;
const SHIFT = 8;

/** Keys as a French AZERTY keyboard sends them, which `page.keyboard` can't: it types on QWERTY. */
async function azerty(page: Page) {
	const cdp = await page.context().newCDPSession(page);
	return async (key: string, code: string, modifiers = 0) => {
		const text = key.length === 1 && !(modifiers & (ALT | CTRL)) ? key : "";
		const event = { key, code, modifiers };
		await cdp.send("Input.dispatchKeyEvent", {
			type: "keyDown",
			text,
			...event,
		});
		await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
	};
}

test("every shortcut on an AZERTY keyboard", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "fr");
	await page.goto(`/?${MOCK}&mockMine=8`);
	await expect(title(page, "Vue du salon")).toBeVisible();
	const press = await azerty(page);

	const games = "Gravi_Emerald Gravi_Zelda Ash Misty Brock Gary Link Zelda";
	for (const [i, name] of games.split(" ").entries()) {
		await press("&é\"'(-è_"[i], `Digit${i + 1}`, ALT);
		await expect(page).toHaveURL(new RegExp(`/slot/${name}$`));
	}
	await press("ArrowLeft", "ArrowLeft", ALT);
	await expect(page).toHaveURL(/\/slot\/Link$/);
	await press("ArrowRight", "ArrowRight", ALT);
	await expect(title(page, "Zelda")).toBeVisible();

	await press("/", "Period", SHIFT);
	await expect(main(page).getByRole("searchbox")).toBeFocused();
	await expect(main(page).getByRole("searchbox")).toHaveValue("");
	await page.keyboard.press("Escape");
	await expect(column(page)).toBeFocused();
	const dialog = (name: string) => page.getByRole("dialog", { name });
	await press("r", "KeyR", ALT);
	await expect(dialog("Demander un indice pour Zelda")).toBeVisible();
	await page.keyboard.press("Escape");
	await press("?", "KeyM", SHIFT);
	await expect(dialog("Raccourcis clavier")).toBeVisible();
	await press("k", "KeyK", CTRL);
	await expect(dialog("Raccourcis clavier")).toBeHidden();
	await expect(dialog("Aller où vous voulez")).toBeVisible();
	await press("n", "KeyN", ALT);
	await expect(dialog("Aller où vous voulez")).toBeHidden();
	await expect(dialog("Notifications")).toBeVisible();
	await page.keyboard.press("Escape");

	await press("h", "KeyH", ALT);
	await expect(title(page, "Indices")).toBeVisible();
	await press(",", "KeyM", CTRL);
	await expect(title(page, "Réglages")).toBeVisible();
	await press("c", "KeyC", ALT);
	await expect(chat(page)).toBeFocused();
	await press("à", "Digit0", ALT);
	await expect(title(page, "Vue du salon")).toBeVisible();
	expect(errors).toEqual([]);
});

test("typed in any field, the keys of the shortcuts only write", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "fr");
	await page.goto(`${EMERALD}?${MOCK}`);
	const press = await azerty(page);

	/** Types in the field that has the focus, or in `field`. */
	async function types(field: Locator, open = 0) {
		await field.focus();
		const { pathname } = new URL(page.url());
		const select = await field.evaluate((el) => el.tagName === "SELECT");
		for (const [key, code, modifiers] of [
			["/", "Period", SHIFT],
			["?", "KeyM", SHIFT],
			["1", "Digit1", SHIFT],
			["à", "Digit0"],
			["é", "Digit2"],
			// AltGr, as Linux sends it.
			["@", "Digit0"],
			[",", "KeyM"],
			["h", "KeyH"],
		] as const)
			await press(key, code, modifiers);
		await expect(field).toBeFocused();
		if (!select) await expect(field).toHaveValue("/?1àé@,h");
		await expect(page.locator("dialog[open]")).toHaveCount(open);
		expect(new URL(page.url()).pathname).toBe(pathname);
	}

	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await types(chat(page));
	await types(main(page).getByRole("searchbox"));
	await page.keyboard.press("Escape");
	await press("r", "KeyR", ALT);
	const form = page.getByRole("dialog");
	await types(form.getByLabel("Nom"), 1);
	await types(form.getByLabel("Indice sur"), 1);
	await press("k", "KeyK", CTRL);
	await types(page.getByRole("combobox", { name: /^Aller à/ }), 1);

	await press(",", "KeyM", CTRL);
	await types(main(page).getByRole("combobox", { name: "Langue" }));
	await page.goto(`/room/room-1/edit?${MOCK}`);
	for (const id of ["name", "password", "room-url", "server"]) {
		const field = main(page).locator(`#${id}`);
		await field.fill("");
		await types(field);
	}
	expect(errors).toEqual([]);
});
