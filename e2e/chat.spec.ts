import { expect, type Page, test } from "@playwright/test";
import { fail } from "./hold.ts";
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

test("the chat keeps its lines, position and draft on every page", async ({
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

	await entry(page, /^Gravi_Zelda/).click();
	await expect(page).toHaveURL(/Gravi_Zelda$/);
	expect(await scrollTop()).toBe(300);
	await scrollTo(120);
	for (const [name, url] of [
		[/^Hints/, /\/hints$/],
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
	for (const url of [/\/settings$/, /\/hints$/, /Zelda$/, /\/room-1$/]) {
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
