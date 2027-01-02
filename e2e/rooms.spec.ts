import { expect, type Locator, type Page, test } from "@playwright/test";
import { fail, hold } from "./hold.ts";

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

/** The ids of the rooms the app asked to connect, in order. */
const connected = (page: Page) =>
	page.evaluate(() =>
		(
			window as unknown as {
				__mockIpcCalls: { cmd: string; args: { id: string } }[];
			}
		).__mockIpcCalls
			.filter((c) => c.cmd === "activate_room")
			.map((c) => c.args.id),
	);

test("empty state, then delete one room and open the other", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");

	await page.goto("/?mockRooms=0");
	await expect(
		page.getByRole("heading", { name: "No saved rooms yet" }),
	).toBeVisible();
	await expect(page.getByRole("link", { name: "Add a room" })).toBeVisible();

	await page.goto("/?mockRooms=2");
	const rows = page.getByRole("listitem");
	await expect(rows).toHaveCount(2);
	const room1 = page.getByRole("listitem", { name: "Room 1" });
	const room2 = page.getByRole("listitem", { name: "Room 2" });
	await expect(room1).toContainText("archipelago.gg:38280");
	await expect(room1).toContainText("2 of your games, seed SEED1");
	await expect(
		room1.getByRole("img", { name: "Password protected" }),
	).toBeVisible();
	await expect(room2).toContainText("archipelago.gg:38281");
	await expect(room2).toContainText("SEED2");
	await expect(
		room2.getByRole("img", { name: "Password protected" }),
	).toHaveCount(0);

	await page.getByRole("button", { name: "Delete Room 1" }).click();
	const dialog = page.getByRole("dialog", { name: "Delete Room 1?" });
	await expect(dialog).toBeVisible();
	await dialog.getByRole("button", { name: "Delete" }).click();
	await expect(room1).toHaveCount(0);
	await expect(rows).toHaveCount(1);
	// Its button is gone: the focus stays on the page.
	await expect(page.getByRole("main")).toBeFocused();
	const calls = await page.evaluate(
		() =>
			(window as unknown as { __mockIpcCalls: { cmd: string }[] })
				.__mockIpcCalls,
	);
	expect(calls).toContainEqual({ cmd: "delete_room", args: { id: "room-1" } });

	await page.getByRole("button", { name: "Connect to Room 2" }).click();
	await expect(page).toHaveURL(/\/room\/room-2$/);

	expect(errors).toEqual([]);
});

test("cancelling the confirmation keeps the room", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("button", { name: "Delete Room 1" }).click();
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(page.getByRole("dialog")).toHaveCount(0);
	await expect(page.getByRole("listitem", { name: "Room 1" })).toBeVisible();
});

test("a password left in the keyring after a delete comes as a notification, kept after a reload", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockNoKeyring=1");
	await page.getByRole("button", { name: "Delete Room 1" }).click();
	await page
		.getByRole("dialog")
		.getByRole("button", { name: "Delete" })
		.click();
	await expect(
		page.getByRole("heading", { name: "No saved rooms yet" }),
	).toBeVisible();
	await expect(page.getByRole("main")).toBeFocused();
	await expect(page.getByRole("alert")).toHaveCount(0);
	const popUp = page.getByRole("group", { name: "Room 1" });
	await expect(popUp).toContainText(
		"Room deleted, but its password could not be removed from the system keyring.",
	);
	const bell = page.getByRole("button", { name: "Notifications, 1 new" });
	await expect(bell).toBeVisible();
	await page.reload();
	await expect(bell).toBeVisible();
	await expect(popUp).toHaveCount(0);
	expect(errors).toEqual([]);
});

test("the connected room can be opened or disconnected, the others connected", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=3&mockActive=1&mockTicks=0");
	await page.getByRole("link", { name: /switch room$/ }).click();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText("Rooms");

	const main = page.getByRole("main");
	const actions = (name: string) =>
		main
			.getByRole("listitem", { name })
			.locator("a, button")
			.evaluateAll((all) => all.map((e) => e.textContent || e.ariaLabel));
	expect(await actions("Room 1")).toEqual([
		"Disconnect",
		"Open",
		"Edit",
		"Delete Room 1",
	]);
	expect(await actions("Room 2")).toEqual(["Connect", "Edit", "Delete Room 2"]);
	const state = main.getByText("Connected", { exact: true });
	await expect(state).toHaveCount(1);

	await main.getByRole("link", { name: "Open Room 1" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await page.goBack();

	// The sidebar and the chat empty at once, and the same button connects again.
	await page.getByRole("button", { name: "Disconnect" }).focus();
	await page.keyboard.press("Enter");
	const connect = page.getByRole("button", { name: "Connect to Room 1" });
	await expect(connect).toBeFocused();
	await expect(state).toHaveCount(0);
	await expect(page.getByRole("log")).toHaveCount(0);
	await expect(page.getByRole("navigation").getByRole("listitem")).toHaveCount(
		0,
	);
	expect(await connected(page)).toEqual([]);
	await page.keyboard.press("Enter");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	expect(await connected(page)).toEqual(["room-1"]);
	expect(errors).toEqual([]);
});

test("a failure to disconnect, connect or delete is announced, and keeps the focus", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2&mockActive=1&mockTicks=0");
	await page.getByRole("link", { name: /switch room$/ }).click();
	await fail(page, /^(disconnect_room|activate_room|delete_room)$/);
	const alert = page.getByRole("alert");
	const disconnect = page.getByRole("button", { name: "Disconnect" });
	await disconnect.click();
	await expect(alert).toHaveText("Could not disconnect.");
	await expect(disconnect).toBeFocused();
	await expect(page.getByRole("log")).toBeVisible();

	const connect = page.getByRole("button", { name: "Connect to Room 2" });
	await connect.click();
	await expect(alert).toHaveText("Could not connect to the room.");
	await expect(connect).toBeFocused();

	await page.getByRole("button", { name: "Delete Room 2" }).click();
	const dialog = page.getByRole("dialog");
	await dialog.getByRole("button", { name: "Delete" }).click();
	await expect(dialog.getByRole("alert")).toHaveText(
		"Could not delete the room.",
	);
	await page.keyboard.press("Escape");
	await expect(dialog).toHaveCount(0);
	await expect(page.getByRole("listitem", { name: "Room 2" })).toBeVisible();
});

test("in a tight column the buttons go under the room's details", async ({
	page,
}) => {
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=2&mockActive=1&mockTicks=0");
	await page.getByRole("link", { name: /changer de salon$/ }).click();
	await page.evaluate(() => document.fonts.ready);
	const tight = (page.viewportSize()?.width ?? 0) < 1080;
	for (const name of ["Room 1", "Room 2"]) {
		const row = page.getByRole("main").getByRole("listitem", { name });
		const details = await row.getByText(/^archipelago\.gg/).boundingBox();
		const edit = await row
			.getByRole("link", { name: /^Modifier/ })
			.boundingBox();
		if (!details || !edit) throw new Error("not shown");
		expect(edit.y > details.y + details.height).toBe(tight);
	}
	expect(
		await page
			.locator("[data-scroll-restoration-id=page]")
			.evaluate((e) => e.scrollWidth - e.clientWidth),
	).toBe(0);
});

test("going back to a disconnected room offers Connect and connects nothing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2&mockActive=1");
	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" })
		.click();
	await page.getByRole("link", { name: /^Room overview/ }).click();
	await page.getByRole("link", { name: /^Hints/ }).click();
	await page.getByRole("link", { name: /^Room overview/ }).click();
	await page.getByRole("link", { name: /switch room$/ }).click();
	await page.getByRole("button", { name: "Disconnect" }).click();

	const heading = page.getByRole("heading", {
		name: "This room isn't connected",
	});
	for (const url of [
		/\/room\/room-1$/,
		/\/room-1\/hints$/,
		/\/room-1$/,
		/\/slot\/Gravi_Emerald$/,
	]) {
		await page.goBack();
		await expect(page).toHaveURL(url);
		await expect(heading).toBeVisible();
		await expect(page.getByRole("main")).toHaveCount(1);
		await expect(page.getByRole("table")).toHaveCount(0);
	}
	expect(await connected(page)).toEqual([]);

	// Connecting stays on the page, and brings its data back.
	await page.getByRole("button", { name: "Connect" }).click();
	await expect(
		page.getByRole("heading", { name: "Gravi_Emerald", exact: true }),
	).toBeVisible();
	await expect(
		page.getByRole("button", { name: "Items received 7" }),
	).toBeVisible();
	await expect(page).toHaveURL(/\/slot\/Gravi_Emerald$/);
	expect(await connected(page)).toEqual(["room-1"]);
	expect(errors).toEqual([]);
});

test("going back to a replaced room keeps the new one connected", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2&mockActive=1");
	await page
		.getByRole("main")
		.getByRole("link", { name: "Gravi_Emerald" })
		.click();
	await page.getByRole("link", { name: /^Room overview/ }).click();
	await page.getByRole("link", { name: /switch room$/ }).click();
	await page.getByRole("button", { name: "Connect to Room 2" }).click();
	await expect(page).toHaveURL(/\/room\/room-2$/);
	await expect(page.getByRole("link", { name: /^Room 2 / })).toBeVisible();

	// Room 2 has a slot of the same name: it must not show as Room 1's.
	await page.goBack();
	await page.goBack();
	await page.goBack();
	await expect(page).toHaveURL(/\/room-1\/slot\/Gravi_Emerald$/);
	await expect(
		page.getByRole("heading", { name: "This room isn't connected" }),
	).toBeVisible();
	await expect(
		page.getByRole("heading", { name: "Gravi_Emerald", exact: true }),
	).toHaveCount(0);
	expect(await connected(page)).toEqual(["room-2"]);
});

test("a room that can't be connected says so", async ({ page }) => {
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: /changer de salon$/ }).click();
	await page.getByRole("button", { name: "Supprimer Room 1" }).click();
	await page
		.getByRole("dialog")
		.getByRole("button", { name: "Supprimer" })
		.click();
	await expect(
		page.getByRole("heading", { name: "Aucun salon enregistré" }),
	).toBeVisible();

	// The page of the room just deleted.
	await page.goBack();
	await expect(
		page.getByRole("heading", { name: "Ce salon n'est pas connecté" }),
	).toBeVisible();
	await page.getByRole("button", { name: "Connecter" }).click();
	await expect(page.getByRole("alert")).toHaveText(
		"Impossible de se connecter au salon.",
	);
	await expect(page.getByRole("button", { name: "Connecter" })).toBeEnabled();
});

const ENGLISH = [
	"Rooms",
	"Add a room",
	"at a time",
	"No saved rooms",
	"seed",
	"of your games",
	"Connected",
	"Disconnect",
	"Edit",
	"Open",
	"Delete",
	"Cancel",
	"Password",
];

test("French pass shows no English", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");

	await page.goto("/?mockRooms=0");
	await expect(
		page.getByRole("heading", { name: "Aucun salon enregistré" }),
	).toBeVisible();
	await expect(
		page.getByRole("link", { name: "Ajouter un salon" }),
	).toBeVisible();
	let text = (await page.locator("body").textContent()) ?? "";
	for (const word of ENGLISH) expect(text).not.toContain(word);

	// The first load opens the active room; go back to the list.
	await page.goto("/?mockRooms=2&mockActive=1");
	await page.getByRole("link", { name: /changer de salon$/ }).click();
	const room1 = page.getByRole("listitem", { name: "Room 1" });
	await expect(room1).toContainText("2 de vos jeux, graine SEED1");
	await expect(room1).toContainText("Connecté");
	await expect(
		room1.getByRole("img", { name: "Protégé par mot de passe" }),
	).toBeVisible();
	await page.getByRole("button", { name: "Supprimer Room 1" }).click();
	await expect(
		page.getByRole("dialog", { name: "Supprimer Room 1 ?" }),
	).toBeVisible();
	// Strip the mock's fixture data (room names, chat lines) before looking for English.
	const chat = (await page.getByRole("log").textContent()) ?? "";
	text = ((await page.locator("body").textContent()) ?? "")
		.replace(chat, "")
		.replaceAll(/Room \d/g, "");
	for (const word of ENGLISH) expect(text).not.toContain(word);

	expect(errors).toEqual([]);
});

test("a room that connects after you went elsewhere doesn't pull you to its page", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/settings?mockRooms=2&mockActive=1&mockTicks=0");
	const rooms = page.getByRole("link", { name: /switch room$/ });
	await rooms.click();
	const answer = await hold(page, "activate_room");
	await page.getByRole("button", { name: "Connect to Room 2" }).click();
	await page.keyboard.press("Control+,");
	const settings = page.getByRole("heading", { level: 1, name: "Settings" });
	await expect(settings).toBeVisible();
	await answer();
	await expect(rooms).toContainText("Room 2");
	// Time for the page that must not open.
	await page.waitForTimeout(200);
	await expect(page).toHaveURL((u) => u.pathname === "/settings");
	await expect(settings).toBeVisible();
});

test("a double click on Connect, Disconnect or Delete sends one command", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/settings?mockRooms=6&mockActive=1&mockTicks=0");
	await page.getByRole("link", { name: /switch room$/ }).click();
	const sent = () =>
		page.evaluate(() =>
			(
				window as unknown as { __mockIpcCalls: { cmd: string }[] }
			).__mockIpcCalls
				.map((c) => c.cmd)
				.filter((c) => /^(activate|disconnect|delete)_room$/.test(c)),
		);

	// Answered before the second click, which must not connect again.
	await page
		.getByRole("button", { name: "Disconnect" })
		.dblclick({ delay: 60 });
	const connect = page.getByRole("button", { name: "Connect to Room 1" });
	await expect(connect).toBeVisible();
	expect(await sent()).toEqual(["disconnect_room"]);

	// Answered after it.
	const connecting = await hold(page, "activate_room");
	await connect.dblclick();
	await connecting();
	await expect(page).toHaveURL(/\/room\/room-1$/);
	expect(await sent()).toEqual(["disconnect_room", "activate_room"]);
	await page.keyboard.press("Alt+ArrowLeft");

	// Delete only asks, also in a window where the answer's button comes under the pointer.
	const remove = page.getByRole("button", { name: "Delete Room 4" });
	const confirm = page
		.getByRole("dialog")
		.getByRole("button", { name: "Delete" });
	const box = async (of: Locator) => {
		const b = await of.boundingBox();
		if (!b) throw new Error("not shown");
		return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
	};
	await page.setViewportSize({ width: 1085, height: 700 });
	await remove.click();
	const [from, to] = [await box(remove), await box(confirm)];
	await page.keyboard.press("Escape");
	// The dialog stays in the middle.
	const height = Math.round(700 + 2 * (from.y - to.y));
	await page.setViewportSize({ width: 1085, height });
	await remove.dblclick();
	await expect(confirm).toBeVisible();
	const [under, over] = [await box(remove), await box(confirm)];
	expect(Math.abs(under.x - over.x)).toBeLessThan(20);
	expect(Math.abs(under.y - over.y)).toBeLessThan(10);
	expect(await sent()).not.toContain("delete_room");

	const deleting = await hold(page, "delete_room");
	await confirm.dblclick();
	await page.keyboard.press("Enter");
	await deleting();
	await expect(remove).toHaveCount(0);
	expect((await sent()).filter((c) => c === "delete_room")).toHaveLength(1);
});
