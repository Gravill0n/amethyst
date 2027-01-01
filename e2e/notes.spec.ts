import { expect, type Page, test } from "@playwright/test";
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

const MOCK = "mockRooms=1&mockActive=1&mockTicks=0";
const EMERALD = "/room/room-1/slot/Gravi_Emerald";
const bell = (page: Page) =>
	page.getByRole("banner").getByRole("button", { name: /^Notifications/ });
const panel = (page: Page) =>
	page.getByRole("dialog", { name: "Notifications" });
const entries = (page: Page, group: string) =>
	panel(page).getByRole("list", { name: group }).getByRole("listitem");
const markAll = (page: Page) =>
	panel(page).getByRole("button", { name: "Mark all as read" });
const title = (page: Page, name: string) =>
	page.getByRole("main").getByRole("heading", { level: 1, name });
const column = (page: Page) =>
	page.locator("[data-scroll-restoration-id=page]");

/** The ids of each read_notes sent. */
const marked = (page: Page) =>
	page.evaluate(() =>
		(
			window as unknown as {
				__mockIpcCalls: { cmd: string; args: { ids: number[] } }[];
			}
		).__mockIpcCalls
			.filter((c) => c.cmd === "read_notes")
			.map((c) => c.args.ids),
	);

/** A new notification; gives its id. */
const add = (page: Page, note: object = {}) =>
	page.evaluate(
		async (note) =>
			(
				await (
					window as unknown as {
						__mockNote: (n: object) => Promise<{ id: number }>;
					}
				).__mockNote(note)
			).id,
		note,
	);

const KEYRING = {
	room: null,
	kind: "keyring",
	slot: null,
	title: "Password still in the keyring",
	body: "Remove it yourself.",
};

for (const [locale, names] of [
	["en", ["Notifications", "Notifications, 1 new", "Notifications, 2 new"]],
	[
		"fr",
		[
			"Notifications",
			"Notifications, 1 nouvelle",
			"Notifications, 2 nouvelles",
		],
	],
] as const)
	test(`the bell says how many are new, ${locale}`, async ({ page }) => {
		const errors = trackErrors(page);
		await inLocale(page, locale);
		await page.goto(`/?${MOCK}`);
		await expect(bell(page)).toHaveAccessibleName(names[0]);
		await expect(bell(page)).toHaveText("");
		for (const n of [1, 2]) {
			await add(page);
			await expect(bell(page)).toHaveAccessibleName(names[n]);
			await expect(bell(page)).toHaveText(`${n}`);
		}
		expect(errors).toEqual([]);
	});

test("more than 99 show as 99+, and the top bar stays whole", async ({
	page,
}) => {
	await inLocale(page, "fr");
	await page.goto(`/?${MOCK}&mockNotes=200`);
	await expect(bell(page)).toHaveText("99+");
	await expect(bell(page)).toHaveAccessibleName("Notifications, 100 nouvelles");
	await page.evaluate(() => document.fonts.ready.then(() => {}));
	const bar = await page.getByRole("banner").boundingBox();
	const box = await bell(page).boundingBox();
	if (!bar || !box) throw new Error("not shown");
	expect(box.width).toBe(40);
	expect(box.x + box.width).toBe(bar.x + bar.width - 16);
	const jump = await page
		.getByRole("banner")
		.getByRole("button", { name: /^Aller à/ })
		.boundingBox();
	expect(jump?.width).toBeGreaterThanOrEqual(316);
});

test("the bell and Alt+N open the panel, which marks nothing; Esc, a click outside and Alt+N close it", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=6`);
	await expect(bell(page)).toHaveAccessibleName("Notifications, 3 new");
	await bell(page).click();
	await expect(panel(page)).toBeVisible();
	await expect(entries(page, "New")).toHaveCount(3);
	await expect(entries(page, "Earlier")).toHaveCount(3);
	await expect(entries(page, "New").first()).toHaveText(
		/^Gravi_Emerald is no longer stuck ?Your goal is in logic\nSurf opened 12 new checks\nNew hint: Mach Bike is in Link's world ?2 min\. ago$/,
	);
	// What other players chose is text.
	await expect(entries(page, "New").nth(2)).toContainText(
		"<b>Kirby</b> reached their goal",
	);
	await expect(panel(page).locator("b")).toHaveCount(0);

	// Under the bell, in the page column: the chat stays uncovered.
	const box = await panel(page).boundingBox();
	const under = await bell(page).boundingBox();
	if (!box || !under) throw new Error("not shown");
	expect(box.x + box.width).toBe(under.x + under.width);
	expect(box.y).toBeGreaterThanOrEqual(under.y + under.height);
	await expect(panel(page)).toBeInViewport({ ratio: 1 });

	await page.keyboard.press("Escape");
	await expect(panel(page)).toBeHidden();
	await expect(bell(page)).toBeFocused();

	// From a field, where the focus comes back with the text.
	const chat = page.locator("#chat-input");
	await chat.fill("half a mess");
	for (const close of [
		() => page.keyboard.press("Escape"),
		() => page.mouse.click(5, 300),
		// On the bell, which is behind it.
		() => page.mouse.click(under.x + 20, under.y + 20),
		() => page.keyboard.press("Alt+n"),
	]) {
		await page.keyboard.press("Alt+n");
		await expect(panel(page)).toBeVisible();
		await expect(chat).not.toBeFocused();
		await close();
		await expect(panel(page)).toBeHidden();
		await expect(chat).toBeFocused();
		await expect(chat).toHaveValue("half a mess");
	}
	await expect(page).toHaveURL(/\/room\/room-1$/);

	// A click in the panel isn't outside.
	await page.keyboard.press("Alt+n");
	await panel(page).getByRole("heading", { name: "New" }).click();
	await expect(panel(page)).toBeVisible();
	await expect(bell(page)).toHaveText("3");
	expect(await marked(page)).toEqual([]);
	expect(errors).toEqual([]);
});

test("Alt+N takes the place of another dialog, and gives way to another page", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(`${EMERALD}?${MOCK}&mockNotes=6`);
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await page.keyboard.press("Alt+r");
	await expect(page.getByLabel("Name")).toBeFocused();
	await page.keyboard.press("Alt+n");
	await expect(panel(page)).toBeVisible();
	await expect(page.locator("dialog[open]")).toHaveCount(1);
	await page.keyboard.press("Alt+h");
	await expect(panel(page)).toBeHidden();
	await expect(title(page, "Hints")).toBeVisible();
	await expect(column(page)).toBeFocused();
});

test("an entry opens its game, or the overview, and is then read", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=6`);
	const open = async (keys = "Enter") => {
		await page.keyboard.press(keys);
		await expect(panel(page)).toBeHidden();
		await expect(column(page)).toBeFocused();
	};
	await page.locator("#chat-input").focus();
	await page.keyboard.press("Alt+n");
	// The newest one has the focus.
	await expect(entries(page, "New").first().getByRole("link")).toBeFocused();
	await open();
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(bell(page)).toHaveText("2");

	// One of the page already open.
	const mine = await add(page);
	await page.keyboard.press("Alt+n");
	await open();
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	expect((await marked(page)).at(-1)).toEqual([mine]);

	// A goal, then a game that is no longer yours.
	await bell(page).click();
	await entries(page, "New").filter({ hasText: "Kirby" }).click();
	await expect(panel(page)).toBeHidden();
	await expect(title(page, "Room overview")).toBeVisible();
	await expect(column(page)).toBeFocused();
	await page.keyboard.press("Alt+h");
	await expect(title(page, "Hints")).toBeVisible();
	const other = await add(page, { slot: "Ash", title: "Ash" });
	await page.keyboard.press("Alt+n");
	await open();
	await expect(title(page, "Room overview")).toBeVisible();
	await expect(bell(page)).toHaveText("1");
	const sent = await marked(page);
	expect(sent).toHaveLength(4);
	expect(sent.at(-1)).toEqual([other]);

	// One already read sends nothing.
	await page.keyboard.press("Alt+n");
	await entries(page, "Earlier").first().getByRole("link").click();
	await expect(panel(page)).toBeHidden();
	expect(await marked(page)).toHaveLength(4);
	expect(errors).toEqual([]);
});

test("Mark all as read marks the ones shown, not one that comes meanwhile", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=6`);
	await expect(bell(page)).toHaveText("3");
	await page.keyboard.press("Alt+n");
	const answer = await hold(page, "read_notes");
	await markAll(page).focus();
	await page.keyboard.press("Enter");
	await expect(entries(page, "New")).toHaveCount(0);
	await expect(entries(page, "Earlier")).toHaveCount(6);
	await expect(markAll(page)).toBeDisabled();
	await expect(markAll(page)).toBeFocused();
	// Nothing left to mark.
	await page.keyboard.press("Enter");

	await add(page);
	await answer();
	await expect(entries(page, "New")).toHaveText([/Surf opened 12 new checks/]);
	await expect(entries(page, "Earlier")).toHaveCount(6);
	await expect(markAll(page)).toBeEnabled();
	await expect(bell(page)).toHaveText("1");
	const sent = await marked(page);
	expect(sent).toHaveLength(1);
	expect(sent[0]).toHaveLength(3);
	expect(errors).toEqual([]);
});

test("one that leads nowhere is marked as read by its own button", async ({
	page,
}) => {
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=2`);
	await expect(bell(page)).toHaveText("1");
	const id = await add(page, KEYRING);
	await page.keyboard.press("Alt+n");
	const first = entries(page, "New").first();
	await expect(first).toContainText("Password still in the keyring");
	await expect(first).toContainText("Remove it yourself.");
	await expect(first.getByRole("link")).toHaveCount(0);
	const mark = first.getByRole("button", {
		name: "Mark as read Password still in the keyring",
	});
	await expect(mark).toBeFocused();
	// Held down, it doesn't go on to what takes its place.
	await page.keyboard.down("Enter");
	await page.keyboard.down("Enter");
	await page.keyboard.up("Enter");
	await expect(entries(page, "New")).toHaveCount(1);
	await expect(entries(page, "New").getByRole("link")).toBeFocused();
	const read = entries(page, "Earlier").filter({ hasText: "keyring" });
	await expect(read).toBeVisible();
	await expect(read.getByRole("button")).toHaveCount(0);
	expect(await marked(page)).toEqual([[id]]);
});

test("a held Enter on the bell opens no entry", async ({ page }) => {
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=6`);
	await expect(bell(page)).toHaveText("3");
	await bell(page).focus();
	await page.keyboard.down("Enter");
	await expect(entries(page, "New").first().getByRole("link")).toBeFocused();
	await page.keyboard.down("Enter");
	await page.keyboard.up("Enter");
	await expect(panel(page)).toBeVisible();
	expect(await marked(page)).toEqual([]);
});

test("a failure to save is said in the panel, also after an entry was opened", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=6&mockReadNotesError=1`);
	await expect(bell(page)).toHaveText("3");
	await page.keyboard.press("Alt+n");
	const alert = panel(page).getByRole("alert");
	await expect(alert).toHaveCount(0);
	await markAll(page).focus();
	await page.keyboard.press("Enter");
	await expect(alert).toHaveText(
		"Could not mark as read: could not save the notifications",
	);
	await expect(entries(page, "New")).toHaveCount(3);
	await expect(markAll(page)).toBeFocused();

	await entries(page, "New").first().getByRole("link").click();
	await expect(title(page, "Gravi_Emerald")).toBeVisible();
	await expect(bell(page)).toHaveText("3");
	await page.keyboard.press("Alt+n");
	await expect(alert).toBeVisible();
	expect(errors).toEqual([]);
});

test("with no room connected, and on Add a room", async ({ page }) => {
	const errors = trackErrors(page);
	await inLocale(page, "en");
	await page.goto("/?mockRooms=1&mockTicks=0");
	await bell(page).click();
	await expect(panel(page)).toContainText("No notifications yet");
	await expect(panel(page).getByRole("list")).toHaveCount(0);
	await expect(markAll(page)).toHaveCount(0);
	await page.keyboard.press("Escape");
	await expect(bell(page)).toBeFocused();

	await add(page, KEYRING);
	await expect(bell(page)).toHaveText("1");
	await page.getByRole("link", { name: "Add a room" }).click();
	await expect(page).toHaveURL(/\/rooms\/new$/);
	const server = page.getByLabel("Server", { exact: true });
	await server.fill("localhost");
	await page.keyboard.press("Alt+n");
	await expect(entries(page, "New")).toHaveCount(1);
	await expect(panel(page)).toBeInViewport({ ratio: 1 });
	await page.keyboard.press("Escape");
	await expect(server).toBeFocused();
	await expect(server).toHaveValue("localhost");
	expect(errors).toEqual([]);
});

test("a long history scrolls inside the panel", async ({ page }) => {
	await inLocale(page, "en");
	await page.goto(`/?${MOCK}&mockNotes=200`);
	await expect(bell(page)).toHaveText("99+");
	await page.keyboard.press("Alt+n");
	await expect(panel(page)).toBeInViewport({ ratio: 1 });
	await entries(page, "Earlier").last().getByRole("link").focus();
	await expect(entries(page, "Earlier").last()).toBeInViewport({ ratio: 1 });
	await expect(markAll(page)).toBeInViewport({ ratio: 1 });
});
