import { expect, type Page, test } from "@playwright/test";
import type { ChatEntry, Overview } from "../src/ipc.ts";
import { fail, hold } from "./hold.ts";
import { switchLocale } from "./switch-locale.ts";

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

/** One mock tick now (`window.__mockTick`), instead of waiting for the 2 s interval. The mock is
 * installed by a top-level await, which can finish after the load event. */
async function tick(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(() =>
		(window as unknown as { __mockTick: () => Promise<void> }).__mockTick(),
	);
}

const log = (page: Page) => page.getByRole("log");
const lines = (page: Page) => log(page).getByRole("listitem");

/** Scrolls the log to its top or bottom and waits for the scroll event the panel listens to. */
const scrollLog = (page: Page, to: "top" | "bottom") =>
	log(page).evaluate(
		(el, to) =>
			new Promise<void>((done) => {
				el.addEventListener("scroll", () => done(), { once: true });
				el.scrollTop = to === "top" ? 0 : el.scrollHeight;
			}),
		to,
	);

/** Distance from the log's bottom, in px. */
const fromBottom = (page: Page) =>
	log(page).evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);

const SEEDED = [
	"Join",
	"ItemSend",
	"Hint",
	"Chat",
	"ServerChat",
	"Countdown",
	"CommandResult",
	"Goal",
	"Part",
];

test("chat lists every kind, colours parts, appends ticks and sticks to the bottom", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");

	const panel = page.getByRole("region", { name: "Room chat" });
	await expect(panel).toContainText("Send as Gravi_Emerald");
	await expect(log(page)).toHaveAccessibleName("Room chat");
	for (const kind of SEEDED)
		await expect(
			log(page).locator(`li[data-kind="${kind}"]`).first(),
		).toBeVisible();

	const surf = lines(page)
		.filter({ hasText: "Ash sent Surf" })
		.getByText("Surf", { exact: false })
		.first();
	await expect(surf).toHaveClass(/text-progression/);
	await expect(surf).toHaveAttribute("title", "progression");
	await expect(surf).toHaveText("Surf (progression)");
	const line = lines(page).filter({ hasText: "Ash sent Surf" });
	await expect(line.getByText("Ash", { exact: true })).toHaveClass(
		/text-other/,
	);
	await expect(line.getByText("Gravi_Emerald", { exact: true })).toHaveClass(
		/text-mine/,
	);
	await expect(line.getByText("Route 110")).toHaveClass(/text-location/);
	await expect(line.locator("time")).toHaveAttribute("title", /\d/);
	await expect(log(page).getByText("Misery Mire")).toHaveClass(/text-location/);

	// Ticks append at the bottom.
	const before = await lines(page).count();
	await tick(page);
	await expect.poll(() => lines(page).count()).toBeGreaterThan(before);
	await expect(lines(page).last()).toContainText("Rupee");

	// Fill the log past its height so it scrolls.
	await page.evaluate(async () => {
		const ipc = (
			window as unknown as {
				__TAURI_INTERNALS__: {
					invoke: (cmd: string, args: unknown) => Promise<unknown>;
				};
			}
		).__TAURI_INTERNALS__;
		for (let i = 0; i < 40; i++)
			await ipc.invoke("send_chat", {
				slot: "Gravi_Emerald",
				text: `filler ${i}`,
			});
	});
	await expect(lines(page).last()).toContainText(/filler 39|Rupee/);
	expect(
		await log(page).evaluate((el) => el.scrollHeight > el.clientHeight * 1.5),
	).toBe(true);
	await expect.poll(() => fromBottom(page)).toBeLessThanOrEqual(1);

	// Scrolled up: new lines don't move the view.
	await scrollLog(page, "top");
	const count = await lines(page).count();
	await tick(page);
	await expect.poll(() => lines(page).count()).toBeGreaterThan(count);
	expect(await log(page).evaluate((el) => el.scrollTop)).toBe(0);

	// Back at the bottom: it follows again.
	await scrollLog(page, "bottom");
	const again = await lines(page).count();
	await tick(page);
	await expect.poll(() => lines(page).count()).toBeGreaterThan(again);
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);

	// Docked on the right, as high as the window, at every size.
	const { width, height } = page.viewportSize() ?? { width: 0, height: 0 };
	expect(await panel.boundingBox()).toEqual({
		x: width - 336,
		y: 0,
		width: 336,
		height,
	});
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("chat unavailable without a chat slot", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(page.getByRole("region", { name: "Room chat" })).toContainText(
		"Chat unavailable",
	);
	await expect(log(page)).toHaveCount(0);
	expect(errors).toEqual([]);
});

/** Panel strings that must not leak into French. */
const ENGLISH =
	/\b(Room chat|No messages yet|Chat unavailable|Connected|useful|trap|filler|Send)\b/;

test("French chat panel", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1");
	const panel = page.getByRole("region", { name: "Discussion du salon" });
	await expect(panel).toContainText("Envoyer en tant que Gravi_Emerald");
	await expect(log(page)).toHaveAccessibleName("Discussion du salon");
	await expect(
		page.getByRole("textbox", { name: "Envoyer en tant que Gravi_Emerald" }),
	).toBeVisible();
	await expect(log(page).getByText("Bow", { exact: false })).toHaveAttribute(
		"title",
		"utile",
	);
	await expect(
		log(page).getByText("Ice Trap", { exact: false }),
	).toHaveAttribute("title", "piège");
	// Chat lines are server text; only the panel's own strings are checked.
	const own = await panel.evaluate((el) =>
		[
			el.querySelector("h2")?.textContent ?? "",
			el.querySelector("label")?.textContent ?? "",
			...[...el.querySelectorAll("[title]")].map((t) =>
				t.getAttribute("title"),
			),
			...[...el.querySelectorAll(".sr-only")].map((t) => t.textContent),
		].join("\n"),
	);
	expect(own).not.toMatch(ENGLISH);
	await noHorizontalScroll(page);

	await page.keyboard.press("Alt+1");
	const game = page.getByRole("region", {
		name: "Discussion de Gravi_Emerald",
	});
	await expect(game.getByRole("heading")).toBeVisible();
	const shown = game.getByRole("group", { name: "Messages affichés" });
	await expect(shown.getByRole("button")).toHaveText([
		"Ce jeu",
		"Tout le salon",
	]);

	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordUnavailable");
	await expect(
		page.getByRole("region", { name: "Discussion du salon" }),
	).toContainText("Discussion indisponible");
	expect(errors).toEqual([]);
});

type Call = { cmd: string; args: { slot?: string; text?: string } };
const sends = (page: Page) =>
	page.evaluate(() =>
		(window as unknown as { __mockIpcCalls: Call[] }).__mockIpcCalls
			.filter((c) => c.cmd === "send_chat")
			.map((c) => `${c.args.slot}: ${c.args.text}`),
	);

test("sends messages and commands as the chat slot", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	const input = page.getByRole("textbox", { name: "Send as Gravi_Emerald" });
	await expect(input).toHaveAttribute("placeholder", "Message or !command");
	await expect(input).toHaveAttribute("maxlength", "2000");

	// Reachable by keyboard: Tab from the log lands on the input.
	await log(page).focus();
	await page.keyboard.press("Tab");
	await expect(input).toBeFocused();

	await page.keyboard.type("hello");
	await page.keyboard.press("Enter");
	await expect(input).toHaveValue("");
	await expect(lines(page).last()).toContainText("Gravi_Emerald: hello");
	expect(await sends(page)).toEqual(["Gravi_Emerald: hello"]);

	await input.fill("!hint Surf");
	await page.getByRole("button", { name: "Send" }).click();
	await expect(input).toHaveValue("");
	await expect(
		log(page).locator('li[data-kind="CommandResult"]').last(),
	).toContainText("!hint Surf");
	await expect(log(page).locator('li[data-kind="Chat"]').last()).toContainText(
		"Gravi_Emerald: !hint Surf",
	);
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);

	// Empty or blank input sends nothing.
	await input.fill("   ");
	await input.press("Enter");
	await input.fill("");
	await input.press("Enter");
	// Control characters are refused before any call, and the text is kept.
	await input.fill("a\u0007b");
	await input.press("Enter");
	await expect(page.locator("#chat-note")).toHaveText(
		/^Not sent: a message is 1 to 2000 characters/,
	);
	await expect(input).toHaveValue("a\u0007b");
	expect(await sends(page)).toEqual([
		"Gravi_Emerald: hello",
		"Gravi_Emerald: !hint Surf",
	]);

	// Refused by Rust, for a reason it knows or not: the text is kept, and can be sent again.
	for (const [error, text] of [
		["NotConnected", "still"],
		["a panic", "still here"],
	]) {
		const restore = await fail(page, /^send_chat$/, error);
		await input.fill(text);
		await expect(page.locator("#chat-note")).toBeEmpty();
		await input.press("Enter");
		await expect(input).toHaveAccessibleDescription(
			"Not sent: Gravi_Emerald isn't connected to the room.",
		);
		await expect(input).toHaveValue(text);
		await expect(input).toBeFocused();
		await restore();
	}
	await input.press("Enter");
	await expect(input).toHaveValue("");
	await expect(page.locator("#chat-note")).toBeEmpty();
	expect(await sends(page)).toEqual([
		"Gravi_Emerald: hello",
		"Gravi_Emerald: !hint Surf",
		"Gravi_Emerald: still here",
	]);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("chat slot down: input disabled with its reason, EN and FR", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.getItem("PARAGLIDE_LOCALE") ??
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockChatDown=1");
	const input = page.getByRole("textbox", { name: "Send as Gravi_Emerald" });
	await expect(input).toBeDisabled();
	await expect(page.getByRole("button", { name: "Send" })).toBeDisabled();
	await expect(input).toHaveAccessibleDescription(
		"Sending is unavailable until Gravi_Emerald is connected.",
	);

	await switchLocale(page, "fr");
	const fr = page.getByRole("textbox", {
		name: "Envoyer en tant que Gravi_Emerald",
	});
	await expect(fr).toBeDisabled();
	await expect(fr).toHaveAttribute("placeholder", "Message ou !commande");
	await expect(fr).toHaveAccessibleDescription(
		"Envoi impossible tant que Gravi_Emerald n'est pas connecté.",
	);
	await expect(page.getByRole("button", { name: "Envoyer" })).toBeVisible();
	expect(errors).toEqual([]);
});

/** The tick numbers of the panel's "(Check N)" lines, top to bottom. */
const checks = async (page: Page) =>
	(await lines(page).allTextContents()).flatMap((t) => {
		const n = t.match(/\(Check (\d+)\)/);
		return n ? [Number(n[1])] : [];
	});

/** Waits for a new tick line, then checks every tick line is in order, the newest last. */
async function newestLast(page: Page) {
	const before = Math.max(0, ...(await checks(page)));
	await tick(page);
	await expect
		.poll(async () => Math.max(0, ...(await checks(page))))
		.toBeGreaterThan(before);
	const c = await checks(page);
	expect(c).toEqual([...c].sort((a, b) => a - b));
}

test("chat stays in order after the active room restarts", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");
	await newestLast(page);

	// Saving the active room restarts it: chat ids start over at 0.
	await entry(page, /^Room 1/).click();
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByLabel("Room name (optional)").fill("Renamed");
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(page).toHaveURL(/\/$/);
	await newestLast(page);

	// A restart while the panel is open (like the automatic port refresh): with two lines shown,
	// the new runner's id 0 must not land above the old id 1.
	await tick(page);
	await expect
		.poll(async () => (await checks(page)).length)
		.toBeGreaterThanOrEqual(2);
	await page.evaluate(() =>
		(window as unknown as { __mockRestart: () => void }).__mockRestart(),
	);
	await newestLast(page);
	await expect(log(page).locator('li[data-kind="Join"]')).toHaveCount(0);
	expect(errors).toEqual([]);
});

const entry = (page: Page, name: RegExp) =>
	page.getByRole("navigation", { name: "Main" }).getByRole("link", { name });

/** Enough lines for the log to scroll. */
async function fillLog(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(async () => {
		await document.fonts.ready;
		const { __mockTick } = window as unknown as {
			__mockTick: () => Promise<void>;
		};
		for (let i = 0; i < 40; i++) await __mockTick();
	});
	await expect(lines(page).last()).toContainText("(Check 40)");
}

test("the room's chat keeps its lines, position and draft on every page", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await fillLog(page);
	const input = page.getByRole("textbox", { name: "Send as Gravi_Emerald" });
	const scrollTop = () => log(page).evaluate((el) => el.scrollTop);
	const scrollTo = (top: number) =>
		log(page).evaluate(
			(el, top) =>
				new Promise<void>((done) => {
					el.addEventListener("scroll", () => done(), { once: true });
					el.scrollTop = top;
				}),
			top,
		);
	await input.fill("half a mess");
	// The router saves this position with the overview, and must not bring it back.
	await scrollTo(300);

	await entry(page, /^Hints/).click();
	await expect(page).toHaveURL(/\/hints$/);
	expect(await scrollTop()).toBe(300);
	await scrollTo(120);
	for (const [name, url] of [
		[/^Settings/, /\/settings$/],
		[/^Room 1/, /\/$/],
	] as const) {
		await entry(page, name).click();
		await expect(page).toHaveURL(url);
		await expect(input).toHaveValue("half a mess");
		expect(await scrollTop()).toBe(120);
	}

	// Hidden on "Add a room", where lines still arrive.
	const count = await lines(page).count();
	await page.getByRole("link", { name: "Add a room" }).click();
	await expect(page).toHaveURL(/\/rooms\/new$/);
	await expect(log(page)).toHaveCount(0);
	await expect(input).toHaveCount(0);
	expect(await page.getByRole("main").count()).toBe(1);
	await tick(page);
	await page.goBack();
	await expect(lines(page)).toHaveCount(count + 1);
	await expect(input).toHaveValue("half a mess");
	expect(await scrollTop()).toBe(120);

	// Back to the overview, which was left at 300.
	for (const url of [/\/settings$/, /\/hints$/, /\/room-1$/]) {
		await page.goBack();
		await expect(page).toHaveURL(url);
	}
	await expect(page.getByRole("table").first()).toBeVisible();
	expect(await scrollTop()).toBe(120);

	// At the bottom it goes on following, also while hidden.
	await scrollLog(page, "bottom");
	await entry(page, /^Room 1/).click();
	await page.getByRole("link", { name: "Add a room" }).click();
	await expect(log(page)).toHaveCount(0);
	await tick(page);
	await page.goBack();
	await expect(lines(page).last()).toContainText("(Check 42)");
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);

	await input.press("Enter");
	await expect(input).toHaveValue("");
	await expect(lines(page).filter({ hasText: "half a mess" })).toHaveCount(1);
	expect(errors).toEqual([]);
});

test("another room starts with an empty chat and no draft", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2&mockActive=1&mockTicks=0");
	await expect(lines(page).first()).toBeVisible();
	const input = page.getByRole("textbox", { name: "Send as Gravi_Emerald" });
	await input.fill("for Room 1 only");
	await entry(page, /^Room 1/).click();
	await page.getByRole("button", { name: "Connect to Room 2" }).click();
	await expect(entry(page, /^Room 2/)).toBeVisible();
	await expect(log(page)).toHaveText("No messages yet");
	await expect(input).toHaveValue("");
	await tick(page);
	await expect(lines(page)).toHaveCount(1);

	// No room, no chat.
	await entry(page, /^Room 2/).click();
	await page.getByRole("button", { name: "Disconnect" }).click();
	await expect(entry(page, /^Rooms/)).toBeVisible();
	await expect(log(page)).toHaveCount(0);
	expect(errors).toEqual([]);
});

const heading = (page: Page, name: string) =>
	page.getByRole("region", { name }).getByRole("heading", { name });
const view = (page: Page, name: "This game" | "Whole room") =>
	page
		.getByRole("group", { name: "Messages shown" })
		.getByRole("button", { name });
const sendAs = (page: Page, slot: string) =>
	page.getByRole("textbox", { name: `Send as ${slot}` });

test("a game's page shows its own chat and sends as that game", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0");
	await expect(heading(page, "Room chat")).toBeVisible();
	await expect(view(page, "This game")).toHaveCount(0);

	await entry(page, /^Gravi_Emerald/).click();
	await expect(heading(page, "Chat for Gravi_Emerald")).toBeVisible();
	await expect(log(page)).toHaveAccessibleName("Chat for Gravi_Emerald");
	await expect(view(page, "This game")).toHaveAttribute("aria-pressed", "true");
	await expect(lines(page)).toHaveText([
		/Ash sent Surf/,
		/Hookshot/,
		/anyone has my Surf/,
		/room closes in 2 hours/,
		/Unknown command: !foo/,
	]);
	await sendAs(page, "Gravi_Emerald").fill("!hint");
	await page.keyboard.press("Enter");
	const answer = lines(page).filter({ hasText: "You have 12 points" });
	await expect(answer).toBeVisible();

	await sendAs(page, "Gravi_Emerald").fill("half a mess");
	await page.keyboard.press("Alt+2");
	await expect(heading(page, "Chat for Gravi_Zelda")).toBeVisible();
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("half a mess");
	await expect(lines(page)).toHaveText([
		/found their Bow/,
		/anyone has my Surf/,
		/room closes in 2 hours/,
		/Gravi_Emerald: !hint/,
	]);

	// The whole room, also on the next game, each still sending as itself.
	await view(page, "Whole room").click();
	await expect(heading(page, "Room chat")).toBeVisible();
	await expect(log(page)).toHaveAccessibleName("Room chat");
	await expect(answer).toBeVisible();
	await page.keyboard.press("Alt+1");
	await expect(sendAs(page, "Gravi_Emerald")).toHaveValue("half a mess");
	await expect(view(page, "Whole room")).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(answer).toBeVisible();
	await page.keyboard.press("Alt+2");
	await sendAs(page, "Gravi_Zelda").press("Enter");
	await expect(lines(page).last()).toContainText("Gravi_Zelda: half a mess");
	expect(await sends(page)).toEqual([
		"Gravi_Emerald: !hint",
		"Gravi_Zelda: half a mess",
	]);

	// The room's own pages have nothing to choose.
	await page.keyboard.press("Alt+0");
	await expect(sendAs(page, "Gravi_Emerald")).toBeVisible();
	await expect(heading(page, "Room chat")).toBeVisible();
	await expect(view(page, "Whole room")).toHaveCount(0);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a line that comes again with one more of your games shows on that game's page too", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto(
		"/room/room-1/slot/Gravi_Zelda?mockRooms=1&mockActive=1&mockTicks=0",
	);
	const others = [
		/found their Bow/,
		/anyone has my Surf/,
		/room closes in 2 hours/,
	];
	await expect(lines(page)).toHaveText(others);
	// The mock never says a line again: this is the event that Rust would send.
	await page.evaluate(async () => {
		const { invoke } = (
			window as unknown as {
				__TAURI_INTERNALS__: {
					invoke: (cmd: string, args?: object) => Promise<unknown>;
				};
			}
		).__TAURI_INTERNALS__;
		const chat = (await invoke("get_chat")) as ChatEntry[];
		const { runner } = (await invoke("get_overview")) as Overview;
		const surf = chat.find((e) => e.line.parts.some((p) => p.text === "Surf"));
		const slots = ["Gravi_Emerald", "Gravi_Zelda"];
		const payload = { runner, lines: [{ ...surf, slots }] };
		await invoke("plugin:event|emit", { event: "chat", payload });
	});
	const both = [/Ash sent Surf/, ...others];
	await expect(lines(page)).toHaveText(both);
	// Once on the first game's page still.
	await page.keyboard.press("Alt+1");
	await expect(heading(page, "Chat for Gravi_Emerald")).toBeVisible();
	await expect(lines(page).filter({ hasText: "Ash sent Surf" })).toHaveCount(1);
});

test("another player's page, or a game of a room that isn't connected, shows the room's chat", async ({
	page,
}) => {
	await useLocale(page, "en");
	for (const path of ["room-1/slot/Misty", "room-2/slot/Gravi_Zelda"]) {
		await page.goto(`/room/${path}?mockRooms=2&mockActive=1&mockTicks=0`);
		await expect(page.getByRole("main")).toBeVisible();
		await expect(heading(page, "Room chat")).toBeVisible();
		await expect(sendAs(page, "Gravi_Emerald")).toBeVisible();
		await expect(view(page, "This game")).toHaveCount(0);
	}
});

test("each view of the chat starts at the bottom, and stays where you read", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockMine=4");
	await fillLog(page);
	await scrollLog(page, "top");
	await entry(page, /^Gravi_Emerald/).click();
	await expect(heading(page, "Chat for Gravi_Emerald")).toBeVisible();
	const scrolls = () =>
		log(page).evaluate((el) => el.scrollHeight > el.clientHeight + 50);
	for (let i = 0; i < 12; i++) {
		await sendAs(page, "Gravi_Emerald").fill(`line ${i}`);
		await page.keyboard.press("Enter");
		await expect(sendAs(page, "Gravi_Emerald")).toHaveValue("");
	}
	await expect.poll(scrolls).toBe(true);
	await expect.poll(() => fromBottom(page)).toBeLessThanOrEqual(1);

	// Reading further up: no new line moves it, whether this game's or not.
	await scrollLog(page, "top");
	const count = await lines(page).count();
	await expect
		.poll(async () => {
			await tick(page);
			return lines(page).count();
		})
		.toBeGreaterThan(count);
	expect(await log(page).evaluate((el) => el.scrollTop)).toBe(0);

	await view(page, "Whole room").click();
	await expect(heading(page, "Room chat")).toBeVisible();
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);

	// The same lines on every page now, though the log is lower where there are buttons, or a note
	// under the field.
	await page.keyboard.press("Alt+0");
	await expect(view(page, "Whole room")).toHaveCount(0);
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);
	await entry(page, /^Misty/).click();
	await expect(sendAs(page, "Misty")).toBeDisabled();
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);
});

test("a draft follows you to a game that can't send, and a send ends where it began", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockTicks=0&mockMine=4");
	await entry(page, /^Gravi_Emerald/).click();
	const note = page.locator("#chat-note");

	// The error names the game it was sent as, so it stays behind.
	let restore = await fail(page, /^send_chat$/, "NotConnected");
	await sendAs(page, "Gravi_Emerald").fill("hello");
	await page.keyboard.press("Enter");
	await expect(note).toHaveText(/^Not sent: Gravi_Emerald/);
	await page.keyboard.press("Alt+2");
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("hello");
	await expect(note).toBeEmpty();
	await restore();

	await entry(page, /^Misty/).click();
	await expect(sendAs(page, "Misty")).toBeDisabled();
	await expect(sendAs(page, "Misty")).toHaveValue("hello");
	await expect(note).toHaveText(/until Misty is connected/);

	// Sent as Emerald, and answered on Zelda's page, where you wrote on: what you wrote stays.
	await page.keyboard.press("Alt+1");
	let answer = await hold(page, "send_chat");
	await sendAs(page, "Gravi_Emerald").press("Enter");
	await page.keyboard.press("Alt+2");
	await sendAs(page, "Gravi_Zelda").fill("hello Zelda");
	await answer();
	const send = page.getByRole("button", { name: "Send", exact: true });
	await expect(send).toBeEnabled();
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("hello Zelda");
	await expect(lines(page).last()).toContainText("Gravi_Emerald: hello");

	// Untouched since, it is gone: it was sent.
	await page.keyboard.press("Alt+1");
	answer = await hold(page, "send_chat");
	await sendAs(page, "Gravi_Emerald").press("Enter");
	await page.keyboard.press("Alt+2");
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("hello Zelda");
	await answer();
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("");

	// Refused by then: kept, and nothing said under the other game's name.
	await page.keyboard.press("Alt+1");
	await sendAs(page, "Gravi_Emerald").fill("lost?");
	restore = await fail(page, /^send_chat$/, "NotConnected");
	answer = await hold(page, "send_chat");
	await sendAs(page, "Gravi_Emerald").press("Enter");
	await page.keyboard.press("Alt+2");
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("lost?");
	await answer();
	await expect(send).toBeEnabled();
	await expect(sendAs(page, "Gravi_Zelda")).toHaveValue("lost?");
	await expect(note).toBeEmpty();
	await restore();
	expect(errors).toEqual([]);
});
