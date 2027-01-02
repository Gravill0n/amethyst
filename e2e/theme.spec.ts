import { expect, type Page, test } from "@playwright/test";

// The app is dark whatever the system asks for.
test.use({ colorScheme: "light" });

test("the document is dark before any script or stylesheet", async ({
	request,
}) => {
	const html = await (await request.get("/")).text();
	expect(html).toContain('<meta name="color-scheme" content="dark" />');
});

/** What `measure` finds on the page, or in the dialog open on it. */
type Look = {
	/** Elements with a light background. */
	light: string[];
	/** Text or actions cut off, and what scrolls sideways. */
	cut: string[];
	/** Every word shown, without the columns' headers: Hints has fewer columns when narrow. */
	words: string[];
};

function measure(): Look {
	const ctx = document
		.createElement("canvas")
		.getContext("2d", { willReadFrequently: true });
	if (!ctx) throw new Error("no canvas");
	// Drawn on a canvas, so that any CSS colour syntax reads as RGBA.
	const light = [...document.querySelectorAll("body *")]
		.filter((el) => {
			ctx.clearRect(0, 0, 1, 1);
			ctx.fillStyle = getComputedStyle(el).backgroundColor;
			ctx.fillRect(0, 0, 1, 1);
			const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data;
			return a > 0 && Math.min(r, g, b) > 170;
		})
		.map((el) => el.outerHTML.slice(0, 120));

	const cut = [
		...document.querySelectorAll(
			"html, nav, nav ul, [data-scroll-restoration-id=page], main, dialog[open]",
		),
	]
		.filter((el) => el.scrollWidth > el.clientWidth)
		.map((el) => `scrolls sideways: ${el.outerHTML.slice(0, 80)}`);
	if (document.documentElement.scrollHeight > innerHeight)
		cut.push("the window scrolls");

	const top = document.querySelector("dialog[open]") ?? document.body;
	/** Whether `el` is shown on the screen, not only read out. */
	const shown = (el: Element) => {
		if (
			!el.checkVisibility({ opacityProperty: true, visibilityProperty: true })
		)
			return false;
		for (let e: Element | null = el; e; e = e.parentElement)
			if (getComputedStyle(e).clipPath === "inset(50%)") return false;
		return true;
	};
	/** Whether what is at `r` in `el` goes past the box that clips it. */
	const past = (r: DOMRect, el: Element) => {
		let box: Element | null = el;
		while (box && getComputedStyle(box).overflowX === "visible")
			box = box.parentElement;
		const { left, right } = (
			box ?? document.documentElement
		).getBoundingClientRect();
		return r.left < left - 1 || r.right > right + 1;
	};
	for (const el of top.querySelectorAll("a, button, input, select, summary"))
		if (
			el.parentElement &&
			shown(el) &&
			past(el.getBoundingClientRect(), el.parentElement)
		)
			cut.push(`action cut off: ${el.outerHTML.slice(0, 120)}`);

	const words: string[] = [];
	const texts = document.createTreeWalker(top, NodeFilter.SHOW_TEXT);
	const range = document.createRange();
	while (texts.nextNode()) {
		const text = texts.currentNode as Text;
		const el = text.parentElement;
		if (!el || !text.data.trim() || !shown(el)) continue;
		if (el.closest("select, datalist")) continue;
		range.selectNodeContents(text);
		if (past(range.getBoundingClientRect(), el))
			cut.push(`text cut off: ${text.data}`);
		if (el.closest("main, dialog") && !el.closest("[scope=col]"))
			words.push(...text.data.trim().split(/\s+/));
	}
	return { light, cut, words };
}

const MOCK = "mockRooms=2&mockActive=1&mockMine=9&mockTicks=0";
const SLOT = "/room/room-1/slot/Gravi_Emerald";
const LONG_NAME = `Gravi_Emerald${"LongUnbroken".repeat(5)}`;
const LONG = `${MOCK}&mockNames=long&mockPortChanged=1`;
const LONG_SLOT = `/room/room-1/slot/${LONG_NAME}`;
/** Each page and dialog: its address, then what opens it. The locators fit both languages. */
const SCREENS: Record<string, [string, ((page: Page) => Promise<void>)?]> = {
	overview: [`/room/room-1?${MOCK}`],
	"overview, with all it can say": [
		`/room/room-1?${MOCK}&mockGoalDone=1&mockLogic=Stuck&mockPortChanged=1&mockWebTracker=1&mockBanner=PasswordRejected`,
	],
	game: [`${SLOT}?view=left&${MOCK}`],
	"game, items": [`${SLOT}?tab=items&${MOCK}`],
	"game, hints": [`${SLOT}?tab=hints&state=all&${MOCK}`],
	"overview, locked games": [`/room/room-1?${MOCK}&mockSlotLock=1`],
	"locked game": [`/room/room-1/slot/Gravi_Zelda?${MOCK}&mockSlotLock=1`],
	"SlotLock slot": [`/room/room-1/slot/Ash?${MOCK}&mockSlotLock=1`],
	"closed room": [
		`/room/room-1?${MOCK}&mockClosed=1`,
		(page) => expect(page.locator("dialog[open]")).toBeVisible(),
	],
	"game without logic": [`${SLOT}?${MOCK}&mockLogic=needs_yaml`],
	hints: [`/room/room-1/hints?state=all&${MOCK}`],
	rooms: [
		`/settings?${MOCK}`,
		async (page) => {
			await page.locator("nav a").first().click();
			await expect(page.locator("main li").first()).toBeVisible();
		},
	],
	"edit a room": [
		`/room/room-1/edit?${MOCK}&mockWebTracker=1`,
		(page) => page.locator("main summary").click(),
	],
	settings: [`/settings?${MOCK}`],
	"settings, not set up": [`/settings?${MOCK}&mockSetup=found`],
	"a room that isn't connected": [`/room/room-2?${MOCK}`],
	"a room that no longer exists": [`/room/gone/edit?${MOCK}`],
	"add a room": [`/rooms/new?${MOCK}`],
	"add a room, step 2": [`/rooms/new?${MOCK}`, findPlayers],
	"room added": [`/rooms/new?${MOCK}`, addRoom],
	"go to anything": [
		`/room/room-1?${MOCK}`,
		async (page) => {
			await page.keyboard.press("Control+k");
			await page.keyboard.type("a");
			await expect(page.getByRole("dialog").getByRole("status")).toHaveText("");
		},
	],
	shortcuts: [`/room/room-1?${MOCK}`, (page) => page.keyboard.press("?")],
	notifications: [
		`/room/room-1?${MOCK}&mockNotes=6&mockReadNotesError=1`,
		async (page) => {
			await page.keyboard.press("Alt+n");
			// The first is "Mark all as read".
			await page.getByRole("dialog").getByRole("button").first().click();
			await expect(page.getByRole("dialog").getByRole("alert")).toBeVisible();
		},
	],
	"notifications, none": [
		`/room/room-1?${MOCK}`,
		(page) => page.keyboard.press("Alt+n"),
	],
	"pop-ups": [`${SLOT}?${MOCK}`, popUps],
	"hint form": [`${SLOT}?${MOCK}`, (page) => page.keyboard.press("Alt+r")],
	"delete a room": [
		`/room/room-1/edit?${MOCK}`,
		(page) => page.locator("main form button").last().click(),
	],
};

async function popUps(page: Page, title = "Gravi_Emerald") {
	await page.evaluate(async (title) => {
		const { __mockNote } = window as unknown as {
			__mockNote: (n: object) => Promise<unknown>;
		};
		for (let i = 0; i < 3; i++) await __mockNote({ title });
	}, title);
	await expect(page.locator("[data-pop-ups] button")).toHaveCount(3);
}

async function addRoom(page: Page, slot?: string) {
	await findPlayers(page, slot);
	await page.locator("main [type=submit]").click();
	await expect(page).toHaveURL(/\?room=/);
}

/** The same with long names without a space, where names show. */
const LONG_SCREENS: typeof SCREENS = {
	overview: [`/room/room-1?${LONG}&mockLogic=Stuck`],
	game: [`${LONG_SLOT}?view=left&${LONG}`],
	"game, items": [`${LONG_SLOT}?tab=items&${LONG}`],
	"game, hints": [`${LONG_SLOT}?tab=hints&state=all&${LONG}`],
	"overview, locked games": [`/room/room-1?${LONG}&mockSlotLock=1`],
	"SlotLock slot": [`/room/room-1/slot/Ash?${LONG}&mockSlotLock=1`],
	"game, checks done": [
		`/room/room-1/slot/${encodeURIComponent("50%/?#<b>&x</b>")}?view=done&${LONG}`,
	],
	hints: [`/room/room-1/hints?state=all&${LONG}&mockChatDown=1`],
	rooms: [`/settings?${LONG}`, SCREENS.rooms[1]],
	"edit a room": [`/room/room-1/edit?${LONG}`, SCREENS["edit a room"][1]],
	"add a room, step 2": [
		`/rooms/new?${LONG}`,
		(page) => findPlayers(page, LONG_NAME),
	],
	"room added": [`/rooms/new?${LONG}`, (page) => addRoom(page, LONG_NAME)],
	"go to anything": [`/room/room-1?${LONG}`, SCREENS["go to anything"][1]],
	notifications: [
		`/room/room-1?${LONG}&mockNotes=200&mockReadNotesError=1`,
		SCREENS.notifications[1],
	],
	"pop-ups": [`${LONG_SLOT}?${LONG}`, (page) => popUps(page, LONG_NAME)],
	"hint form": [`${LONG_SLOT}?${LONG}`, SCREENS["hint form"][1]],
	"delete a room": [`/room/room-1/edit?${LONG}`, SCREENS["delete a room"][1]],
};

async function findPlayers(page: Page, slot = "Gravi_Emerald") {
	await page.locator("#server").fill("localhost:38281");
	await page.locator("#slot").fill(slot);
	await page.locator("main [type=submit]").click();
	await expect(page.locator("main table")).toBeVisible();
}

test.describe("every page and dialog", () => {
	// Sets its own sizes.
	test.skip(({ viewport }) => viewport?.width !== 1440, "once is enough");

	for (const locale of ["en", "fr"])
		for (const [name, [url, open]] of [
			...Object.entries(SCREENS),
			// Long in any language: French, whose own words are the longer ones.
			...Object.entries(locale === "fr" ? LONG_SCREENS : {}).map(
				([name, screen]) => [`${name}, long names`, screen] as const,
			),
		])
			test(`${name}: dark, and whole at every size, ${locale}`, async ({
				page,
			}) => {
				const errors: string[] = [];
				page.on("pageerror", (e) => errors.push(e.message));
				page.on(
					"console",
					(m) => m.type() === "error" && errors.push(m.text()),
				);
				await page.addInitScript(
					(l) => localStorage.setItem("PARAGLIDE_LOCALE", l),
					locale,
				);
				// "Reconnecting in 5 s" stays the same between two sizes, and no pop-up goes.
				await page.clock.install({ time: "2026-01-01T12:00:00" });
				await page.clock.pauseAt("2026-01-01T12:00:01");
				await page.goto(url);
				await expect(page.getByRole("main")).toBeVisible();
				await open?.(page);
				await expect(page.locator("dialog[open]")).toHaveCount(
					/^(closed room|go to|shortcuts|notifications|hint form|delete)/.test(
						name,
					)
						? 1
						: 0,
				);
				await expect(page.locator("body")).toHaveCSS(
					"background-color",
					"rgb(34, 28, 51)",
				);
				await expect(page.locator("html")).toHaveCSS("color-scheme", "dark");
				await page.evaluate(() => document.fonts.ready.then(() => {}));

				let all: string[] | undefined;
				for (const [width, height] of [
					[1440, 900],
					[1280, 800],
					[900, 600],
				]) {
					await page.setViewportSize({ width, height });
					const { light, cut, words } = await page.evaluate(measure);
					expect({ width, light, cut }).toEqual({ width, light: [], cut: [] });
					all ??= words;
					const left = [...words];
					const dropped = all.filter((w) => {
						const i = left.indexOf(w);
						if (i >= 0) left.splice(i, 1);
						return i < 0;
					});
					expect({ width, dropped }).toEqual({ width, dropped: [] });

					if (url.startsWith("/rooms/new")) continue;
					// Both on the whole height, at the two sides.
					const side = width < 1360 ? 72 : 248;
					expect(await page.locator("nav").first().boundingBox()).toEqual({
						x: 0,
						y: 0,
						width: side,
						height,
					});
					expect(
						await page.locator("section:has(> #chat-heading)").boundingBox(),
					).toEqual({ x: width - 336, y: 0, width: 336, height });
				}
				expect(errors).toEqual([]);
			});
});

for (const locale of ["en", "fr"])
	test(`text and headings use the app's own fonts in ${locale}`, async ({
		page,
		baseURL,
	}) => {
		const outside: string[] = [];
		page.on("request", (r) => {
			const { origin, protocol } = new URL(r.url());
			if (protocol !== "data:" && origin !== new URL(baseURL ?? "").origin)
				outside.push(r.url());
		});
		await page.addInitScript(
			(l) => localStorage.setItem("PARAGLIDE_LOCALE", l),
			locale,
		);
		await page.goto("/settings?mockRooms=1&mockActive=1");
		await expect(
			page.getByRole("main").getByRole("heading", { level: 2 }).first(),
		).toHaveCSS("font-family", /^Geologica,/);
		await expect(page.locator("body")).toHaveCSS(
			"font-family",
			/^"Atkinson Hyperlegible Next",/,
		);
		// `load` rejects on a missing or broken file.
		const loaded = await page.evaluate(async () => {
			const faces = await Promise.all([...document.fonts].map((f) => f.load()));
			return faces.map((f) => `${f.family} ${f.weight}`);
		});
		expect(loaded).toHaveLength(4);
		expect(
			await page.evaluate(() => [
				document.fonts.check('600 1em "Geologica"', "œéç ł"),
				document.fonts.check('1em "Atkinson Hyperlegible Next"', "œéç ł"),
			]),
		).toEqual([true, true]);
		expect(outside).toEqual([]);
	});
