import { expect, type Page, test } from "@playwright/test";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

async function noHorizontalScroll(page: Page) {
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth <= window.innerWidth,
		),
	).toBe(true);
}

type Mock = {
	__mockTick: () => Promise<void>;
	__mockHint: (name: string, value: string) => void;
	__mockIpcCalls: { cmd: string }[];
};

async function tick(page: Page) {
	await page.waitForFunction(() => "__mockTick" in window);
	await page.evaluate(() => (window as unknown as Mock).__mockTick());
}

function packUiCalls(page: Page) {
	return page.evaluate(
		() =>
			(window as unknown as Mock).__mockIpcCalls.filter(
				(c) => c.cmd === "get_pack_ui",
			).length,
	);
}

test("the slot page opens on Tracker with a pack, on Details without, and keeps the tab", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		if (!localStorage.getItem("PARAGLIDE_LOCALE"))
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();

	const tracker = page.getByRole("tab", { name: "Tracker" });
	const details = page.getByRole("tab", { name: "Details" });
	await expect(tracker).toHaveAttribute("aria-selected", "true");
	await expect(details).toHaveAttribute("aria-selected", "false");
	await expect(page.locator("[data-layout]")).toBeAttached();
	await expect(page.getByText("Loading the tracker…")).toHaveCount(0);
	await expect(
		page.getByRole("heading", { name: "Received items" }),
	).toHaveCount(0);
	// The UI is fetched once; ticks only pull the state.
	for (let i = 0; i < 3; i++) await tick(page);
	await expect.poll(() => packUiCalls(page)).toBe(1);
	await noHorizontalScroll(page);

	// Details keeps the M2 page, and the tab survives a reload.
	await details.click();
	await expect(page).toHaveURL(/\?view=details$/);
	await page.reload();
	await expect(details).toHaveAttribute("aria-selected", "true");
	await expect(
		page.getByRole("heading", { name: "Received items" }),
	).toBeVisible();
	await expect(
		page.getByRole("heading", { name: "Missing locations" }),
	).toBeVisible();
	await expect(page.getByLabel("Pack", { exact: true })).toBeVisible();
	await noHorizontalScroll(page);

	// Arrow keys move between the tabs.
	await details.focus();
	await page.keyboard.press("ArrowLeft");
	await expect(tracker).toBeFocused();
	await expect(tracker).toHaveAttribute("aria-selected", "true");
	await page.keyboard.press("ArrowRight");
	await expect(details).toHaveAttribute("aria-selected", "true");

	// French labels.
	await page.getByRole("button", { name: "FR", exact: true }).click();
	await expect(page.getByRole("tab", { name: "Détails" })).toHaveAttribute(
		"aria-selected",
		"true",
	);
	await page.getByRole("tab", { name: "Suivi" }).click();
	await expect(page).toHaveURL(/\?view=tracker$/);
	await expect(page.getByRole("tab", { name: "Suivi" })).toHaveAttribute(
		"aria-selected",
		"true",
	);
	await page.getByRole("button", { name: "EN", exact: true }).click();

	// No pack: Details first, and the tracker tab says why it is empty.
	await page.getByRole("link", { name: "Back to the room" }).click();
	await page.getByRole("link", { name: "Gravi_Zelda" }).click();
	await expect(details).toHaveAttribute("aria-selected", "true");
	await expect(page.getByText("No logic").first()).toBeVisible();
	await tracker.click();
	await expect(
		page.getByText("No pack runs for this slot, so there is no tracker."),
	).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("a pack that maps nothing still runs its tracker for manual tracking", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		if (!localStorage.getItem("PARAGLIDE_LOCALE"))
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1&mockLogic=NoPackLoaded");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page.getByRole("tab", { name: "Tracker" })).toHaveAttribute(
		"aria-selected",
		"true",
	);
	await expect(page.locator("[data-layout]")).toBeAttached();
	await expect(
		page.getByText("No pack runs for this slot, so there is no tracker."),
	).toHaveCount(0);
	// Manual tracking works: a click counts as a manual change.
	await page.getByRole("button", { name: "Lantern" }).first().click();
	await expect(
		page.getByRole("button", { name: "Reset to AP data" }),
	).toHaveAccessibleDescription("Manual changes: 1");
	expect(errors).toEqual([]);
});

test("the mock layout renders its dock, group, tabs and canvas", async ({
	page,
}) => {
	const errors = trackErrors(page);
	const warnings: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "warning") warnings.push(msg.text());
	});
	await page.addInitScript(() => {
		localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);

	const layout = page.locator("[data-layout]");
	const items = layout.getByRole("heading", { name: "Items", exact: true });
	await expect(items).toBeVisible();
	await expect(
		layout.getByRole("heading", { name: "Key Items" }),
	).toBeVisible();
	// The canvas holds its item at its offset.
	await expect(layout.locator("[data-node=canvas]")).toHaveCSS("width", "80px");
	await expect(layout.getByRole("button", { name: "Old Key" })).toBeVisible();
	await expect(layout.getByRole("button", { name: "Lantern" })).toBeVisible();

	const overworld = layout.getByRole("tab", { name: "Overworld" });
	const cave = layout.getByRole("tab", { name: "Cave" });
	const panels = layout.getByRole("tabpanel");
	await expect(overworld).toHaveAttribute("aria-selected", "true");
	await expect(panels).toHaveCount(1);
	// A tab's `icon` is a pack image.
	await expect(cave.locator("img")).toHaveAttribute(
		"src",
		/^data:image\/svg\+xml/,
	);
	await expect(layout.getByRole("group", { name: "overworld" })).toBeVisible();

	// The dock's left column sits beside the tab area.
	const column = await layout
		.locator("section[data-node=group]")
		.first()
		.boundingBox();
	const tabbed = await layout.locator("[data-node=tabbed]").boundingBox();
	if (!column || !tabbed) throw new Error("not laid out");
	expect(column.x + column.width).toBeLessThanOrEqual(tabbed.x);
	expect(tabbed.y).toBeLessThan(column.y + column.height);

	await cave.click();
	await expect(cave).toHaveAttribute("aria-selected", "true");
	await expect(panels).toHaveCount(1);
	await expect(layout.getByRole("group", { name: "cave" })).toBeVisible();
	await expect(layout.locator("[data-map=overworld]")).toHaveCount(0);
	await overworld.click();
	await expect(layout.locator("[data-map=cave]")).toHaveCount(0);

	// Arrow keys move focus and the selection, wrapping around.
	await page.keyboard.press("ArrowRight");
	await expect(cave).toBeFocused();
	await expect(cave).toHaveAttribute("aria-selected", "true");
	await page.keyboard.press("ArrowRight");
	await expect(overworld).toBeFocused();
	await page.keyboard.press("ArrowLeft");
	await expect(cave).toBeFocused();
	await expect(panels).toHaveCount(1);

	// Pack backgrounds (#RRGGBB, #AARRGGBB) and the group's default.
	await expect(layout.locator("[data-node=container]").first()).toHaveCSS(
		"background-color",
		"rgb(32, 32, 32)",
	);
	await expect(layout.locator("[data-node=tabbed]")).toHaveCSS(
		"background-color",
		"rgb(30, 41, 59)",
	);
	await expect(layout.locator("section[data-node=group]").first()).toHaveCSS(
		"background-color",
		"rgba(0, 0, 0, 0.29)",
	);

	await noHorizontalScroll(page);
	expect(warnings).toEqual([
		'Unsupported layout node type "recentpins", not rendered',
	]);
	expect(errors).toEqual([]);
});

test("items react to clicks and keys like PopTracker, and the overrides persist", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
	const layout = page.locator("[data-layout]");
	const dots = layout.locator("[data-overridden]");
	await expect(dots).toHaveCount(0);
	const buttons = () =>
		page.evaluate(() =>
			(
				window as unknown as {
					__mockIpcCalls: { cmd: string; args: { button: string } }[];
				}
			).__mockIpcCalls
				.filter((c) => c.cmd === "click_item")
				.map((c) => c.args.button),
		);
	// Whether the last context menu was suppressed.
	await page.evaluate(() =>
		window.addEventListener("contextmenu", (e) => {
			(window as unknown as { menu: boolean }).menu = !e.defaultPrevented;
		}),
	);

	// The toggle: grey off, left turns it on, right off, middle toggles.
	const GREY = "grayscale(1) brightness(0.667)";
	const lamp = layout.getByRole("button", { name: "Lantern" });
	await expect(lamp.locator("img")).toHaveCSS("filter", GREY);
	await lamp.click();
	await expect(lamp.locator("img")).toHaveCSS("filter", "none");
	await expect(lamp).toHaveAccessibleName("Lantern, set manually");
	await lamp.click({ button: "right" });
	await expect(lamp.locator("img")).toHaveCSS("filter", GREY);
	expect(
		await page.evaluate(() => (window as unknown as { menu: boolean }).menu),
	).toBe(false);
	await lamp.click({ button: "middle" });
	await expect(lamp.locator("img")).toHaveCSS("filter", "none");
	await expect(dots).toHaveCount(1);

	// The progressive loops through its stages back to the first.
	const sword = layout.getByRole("button", { name: "Sword" }).locator("img");
	const first = await sword.getAttribute("src");
	const seen = new Set([first]);
	for (let i = 0; i < 2; i++) {
		const before = await sword.getAttribute("src");
		await sword.click();
		await expect(sword).not.toHaveAttribute("src", before ?? "");
		seen.add(await sword.getAttribute("src"));
	}
	expect(seen.size).toBe(3);
	await sword.click();
	await expect(sword).toHaveAttribute("src", first ?? "");

	// The consumable: green at its maximum, grey below, greyed out at 0.
	const potion = layout.getByRole("button", { name: "Potion" });
	const count = potion.locator("span", { hasText: /^\d+$/ });
	await expect(count).toHaveText("2");
	for (let i = 0; i < 3; i++) await potion.click();
	await expect(count).toHaveText("5");
	await expect(count).toHaveCSS("color", "rgb(31, 255, 31)");
	await potion.click({ button: "right" });
	await expect(count).toHaveText("4");
	await expect(count).toHaveCSS("color", "rgb(220, 220, 220)");

	// Keyboard: Enter is Left, Shift+Enter Right; mouse back/forward are Prev/Next.
	await layout.getByRole("button", { name: "Sword" }).focus();
	await page.keyboard.press("Tab");
	await expect(potion).toBeFocused();
	await page.keyboard.press("Enter");
	await expect(count).toHaveText("5");
	await page.keyboard.press("Shift+Enter");
	await expect(count).toHaveText("4");
	const url = page.url();
	await potion.dispatchEvent("mouseup", { button: 3 });
	await expect(count).toHaveText("3");
	await potion.dispatchEvent("mouseup", { button: 4 });
	await expect(count).toHaveText("4");
	expect(page.url()).toBe(url);
	await expect(dots).toHaveCount(3);
	expect(await buttons()).toEqual([
		"Left",
		"Right",
		"Middle",
		"Left",
		"Left",
		"Left",
		"Left",
		"Left",
		"Left",
		"Right",
		"Left",
		"Right",
		"Back",
		"Forward",
	]);

	// A failed click keeps the tracker and says so until dismissed.
	await page.evaluate(() => {
		const t = (
			window as unknown as {
				__TAURI_INTERNALS__: {
					invoke: (cmd: string, ...rest: unknown[]) => Promise<unknown>;
				};
			}
		).__TAURI_INTERNALS__;
		const invoke = t.invoke;
		t.invoke = (cmd, ...rest) =>
			cmd === "click_item" ? Promise.reject("no pack") : invoke(cmd, ...rest);
	});
	await lamp.click();
	const alert = page.getByRole("alert");
	await expect(alert).toHaveText("The click was not applied: no pack");
	await expect(lamp).toBeVisible();
	await page.getByRole("button", { name: "Dismiss" }).click();
	await expect(alert).toHaveCount(0);
	await expect(lamp).toBeVisible();

	await page.reload();
	await expect(dots).toHaveCount(3);
	await expect(
		page.getByRole("button", { name: "Potion 4, set manually" }),
	).toBeVisible();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

/** Each visible pin's state fills (one when uniform, top/left/bottom/right when split), by location. */
function pinFills(page: Page) {
	return page.evaluate(() =>
		Object.fromEntries(
			[...document.querySelectorAll("[data-pin]")].map((g) => {
				const polys = [...g.querySelectorAll("polygon")];
				// The first is the black border, the last the focus ring.
				return [
					g.getAttribute("data-pin"),
					polys.slice(1, -1).map((p) => p.getAttribute("fill")),
				];
			}),
		),
	);
}

/** A pin's centre in image px, from its box relative to the map image's box. */
async function pinAt(page: Page, location: string, img: [number, number]) {
	const map = await page.locator("[data-map] image").boundingBox();
	const pin = await page
		.locator(`[data-pin="${location}"] polygon`)
		.first()
		.boundingBox();
	if (!map || !pin) throw new Error("not laid out");
	return [
		((pin.x + pin.width / 2 - map.x) / map.width) * img[0],
		((pin.y + pin.height / 2 - map.y) / map.height) * img[1],
	];
}

test("maps draw their pins in PopTracker's colours, shapes and places", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
	const layout = page.locator("[data-layout]");
	await expect(layout.getByRole("tab", { name: "Overworld" })).toHaveAttribute(
		"aria-selected",
		"true",
	);

	// mapwidget.cpp StateColors via triangleValues: green, red, blue, split, grey; hidden has no pin.
	const GREEN = "#20ff20";
	const RED = "#cf1010";
	const hut = layout.getByRole("button", { name: "Hut: reachable" });
	await expect(hut).toBeVisible();
	expect(await pinFills(page)).toEqual({
		"Overworld/Hut": [GREEN],
		"Overworld/Tower": [RED],
		"Overworld/Grove": ["#3040ff"],
		"Overworld/Ruins": [RED, RED, GREEN, GREEN],
		"Overworld/Well": ["#3f3f3f"],
	});
	await expect(layout.locator('[data-pin="Overworld/Shrine"]')).toHaveCount(0);
	// The NO_PRIORITY glow, under the pins.
	const glow = layout.locator("[data-glow]");
	await expect(glow).toHaveCount(1);
	await expect(glow).toHaveAttribute("data-glow", "Overworld/Grove");
	await expect(glow).toHaveAttribute("fill", "rgba(106, 127, 248, 0.8)");

	// Pins are named buttons in Tab order.
	await hut.focus();
	for (const name of [
		"Tower: unreachable",
		"Grove: can be inspected",
		"Ruins: reachable, unreachable",
		"Well: all checked",
	]) {
		await page.keyboard.press("Tab");
		await expect(layout.getByRole("button", { name })).toBeFocused();
	}

	// At 1×, pins keep their image position whatever the viewport.
	for (const size of [
		{ width: 1440, height: 900 },
		{ width: 900, height: 700 },
	]) {
		await page.setViewportSize(size);
		await expect
			.poll(async () => {
				const [x, y] = await pinAt(page, "Overworld/Hut", [800, 600]);
				return Math.abs(x - 150) <= 1 && Math.abs(y - 140) <= 1;
			})
			.toBe(true);
	}

	// The map sits in an array, which grows like PopTracker's: the map fills the space below the
	// toolbar and follows the window both ways, instead of keeping its 200 px minimum.
	const heights: number[] = [];
	for (const size of [
		{ width: 1440, height: 900 },
		{ width: 900, height: 700 },
		{ width: 1440, height: 900 },
	]) {
		await page.setViewportSize(size);
		await expect
			.poll(async () => {
				const box = await page.locator("[data-map=overworld]").boundingBox();
				return box ? Math.round(box.y + box.height) : 0;
			})
			.toBeGreaterThan(size.height - 20);
		heights.push(
			(await page.locator("[data-map=overworld]").boundingBox())?.height ?? 0,
		);
	}
	expect(heights[0]).toBeGreaterThan(heights[1]);
	expect(heights[2]).toBe(heights[0]);

	// A tick makes the ruins' vault reachable: the split pin turns green.
	await tick(page);
	await expect(
		layout.getByRole("button", { name: "Ruins: reachable" }),
	).toBeVisible();
	expect((await pinFills(page))["Overworld/Ruins"]).toEqual([GREEN]);

	// The cave's diamond pin, red until the lantern is on.
	await layout.getByRole("tab", { name: "Cave" }).click();
	const depths = layout.getByRole("button", { name: "Depths: unreachable" });
	await expect(depths).toBeVisible();
	expect(await pinFills(page)).toEqual({ "Cave/Depths": [RED] });
	expect(
		(await depths.locator("polygon").first().getAttribute("points"))?.split(
			" ",
		),
	).toHaveLength(4);
	for (const size of [
		{ width: 900, height: 700 },
		{ width: 1440, height: 900 },
	]) {
		await page.setViewportSize(size);
		await expect
			.poll(async () => {
				const [x, y] = await pinAt(page, "Cave/Depths", [600, 400]);
				return Math.abs(x - 300) <= 1 && Math.abs(y - 200) <= 1;
			})
			.toBe(true);
	}
	await layout.getByRole("button", { name: "Lantern" }).click();
	await expect(
		layout.getByRole("button", { name: "Depths: reachable" }),
	).toBeVisible();

	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("maps zoom with the wheel, pan by drag, reset, and keep it across tabs", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
	const layout = page.locator("[data-layout]");
	const map = layout.getByRole("group", { name: "overworld" });
	await expect(map).toHaveAccessibleDescription(
		"Mouse wheel or + and − to zoom, drag or the arrow keys to pan, middle click or 0 to reset.",
	);
	const hut = layout.getByRole("button", { name: /^Hut:/ });
	const box = async (l = map) => {
		const b = await l.boundingBox();
		if (!b) throw new Error("not laid out");
		return b;
	};
	const image = () => box(map.locator("image"));
	const pin = () => box(hut.locator("polygon").first());
	const centred = async () => {
		const [m, i] = [await box(), await image()];
		return (
			Math.abs(m.x + m.width / 2 - (i.x + i.width / 2)) <= 1 &&
			Math.abs(m.y + m.height / 2 - (i.y + i.height / 2)) <= 1
		);
	};
	await expect(hut).toBeVisible();

	// Three wheel steps up over the hut: ×1.25³, the hut stays under the cursor at its size.
	const [i0, p0] = [await image(), await pin()];
	const cursor = { x: p0.x + p0.width / 2, y: p0.y + p0.height / 2 };
	const scrollY = await page.evaluate(() => window.scrollY);
	await page.mouse.move(cursor.x, cursor.y);
	for (let i = 0; i < 3; i++) await page.mouse.wheel(0, -100);
	await expect(map).toHaveAttribute("data-zoom", String(1.25 ** 3));
	const [i1, p1] = [await image(), await pin()];
	expect(i1.width / i0.width).toBeCloseTo(1.25 ** 3, 2);
	expect(Math.abs(p1.x + p1.width / 2 - cursor.x)).toBeLessThanOrEqual(2);
	expect(Math.abs(p1.y + p1.height / 2 - cursor.y)).toBeLessThanOrEqual(2);
	expect(Math.abs(p1.width - p0.width)).toBeLessThanOrEqual(1);
	expect(await page.evaluate(() => window.scrollY)).toBe(scrollY);

	// Drag left, starting on the hut: the image follows.
	await page.mouse.down();
	await page.mouse.move(cursor.x - 100, cursor.y, { steps: 5 });
	await page.mouse.up();
	await expect
		.poll(async () => Math.abs((await image()).x - (i1.x - 100)))
		.toBeLessThanOrEqual(1);
	// The click after a drag is swallowed: no location popover.
	await expect(page.getByRole("dialog")).toHaveCount(0);
	await page.mouse.move(cursor.x, cursor.y);

	// Wheel out past 1×: the view comes back to the centre.
	for (let i = 0; i < 20 && !(await centred()); i++)
		await page.mouse.wheel(0, 100);
	await expect(map).toHaveAttribute("data-zoom", "1");
	expect(await centred()).toBe(true);

	// Middle click resets.
	await page.mouse.wheel(0, -100);
	await expect(map).toHaveAttribute("data-zoom", "1.25");
	await page.mouse.click(cursor.x, cursor.y, { button: "middle" });
	await expect(map).toHaveAttribute("data-zoom", "1");
	expect(await centred()).toBe(true);

	// Zoom survives a tab switch.
	await page.mouse.wheel(0, -100);
	await page.mouse.wheel(0, -100);
	await expect(map).toHaveAttribute("data-zoom", "1.5625");
	await layout.getByRole("tab", { name: "Cave" }).click();
	await expect(map).toHaveCount(0);
	await layout.getByRole("tab", { name: "Overworld" }).click();
	await expect(map).toHaveAttribute("data-zoom", "1.5625");
	await expect(hut).toBeVisible();

	// Keys on the focused map, with a focus ring.
	await page.keyboard.press("Tab");
	await expect(map).toBeFocused();
	await expect(map).toHaveCSS("outline-style", "solid");
	await page.keyboard.press("+");
	await expect(map).toHaveAttribute("data-zoom", String(1.5625 * 1.25));
	const before = (await image()).x;
	await page.keyboard.press("ArrowRight");
	await expect.poll(async () => (await image()).x).toBeLessThan(before);
	await page.keyboard.press("0");
	await expect(map).toHaveAttribute("data-zoom", "1");
	expect(await centred()).toBe(true);

	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

for (const size of [
	{ width: 1440, height: 900 },
	{ width: 900, height: 700 },
])
	test(`UI hints pick tabs, zoom, pan and reset the map once each (${size.width}×${size.height})`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await page.setViewportSize(size);
		await page.addInitScript(() => {
			localStorage.setItem("PARAGLIDE_LOCALE", "en");
		});
		await page.goto("/?mockRooms=1&mockActive=1");
		await page.getByRole("link", { name: "Gravi_Emerald" }).click();
		await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
		const layout = page.locator("[data-layout]");
		const map = layout.getByRole("group", { name: "overworld" });
		await expect(map.locator("image")).toBeVisible();
		const hint = async (name: string, value: string) => {
			await page.evaluate(
				([n, v]) => (window as unknown as Mock).__mockHint(n, v),
				[name, value],
			);
			await tick(page);
		};
		const tab = (name: string) => layout.getByRole("tab", { name });
		const box = async (l = map) => {
			const b = await l.boundingBox();
			if (!b) throw new Error("not laid out");
			return b;
		};
		/** The screen offset of image point `p` (overworld.png is 800×600) from the map centre. */
		const offset = async (p: [number, number]) => {
			const [m, i] = [await box(), await box(map.locator("image"))];
			const k = i.width / 800;
			return [
				i.x + p[0] * k - (m.x + m.width / 2),
				i.y + p[1] * k - (m.y + m.height / 2),
			];
		};
		const near = async (p: [number, number]) =>
			(await offset(p)).every((d) => Math.abs(d) <= 2);

		await hint("ActivateTab", "Cave");
		await expect(tab("Cave")).toHaveAttribute("aria-selected", "true");
		// A manual switch sticks: the next tick doesn't apply the hint again.
		await tab("Overworld").click();
		await tick(page);
		await expect(tab("Overworld")).toHaveAttribute("aria-selected", "true");

		const w1 = (await box(map.locator("image"))).width;
		await hint("Zoom overworld", "2");
		await expect(map).toHaveAttribute("data-zoom", "2");
		expect((await box(map.locator("image"))).width / w1).toBeCloseTo(2, 2);

		await hint("Pan overworld", "100,100");
		await expect.poll(() => near([100, 100])).toBe(true);
		// A hint for another instance leaves this one alone.
		await hint("Zoom overworld[1]", "3");
		await expect(map).toHaveAttribute("data-zoom", "2");
		// The user can still zoom after a hint; it sticks over plain ticks.
		await map.focus();
		await page.keyboard.press("+");
		await expect(map).toHaveAttribute("data-zoom", "2.5");
		await tick(page);
		await expect(map).toHaveAttribute("data-zoom", "2.5");

		await hint("reset", "");
		await expect(map).toHaveAttribute("data-zoom", "1");
		await expect.poll(() => near([400, 300])).toBe(true);
		await expect(tab("Overworld")).toHaveAttribute("aria-selected", "true");

		// A plain tick changes nothing.
		const before = await offset([400, 300]);
		await tick(page);
		await expect(map).toHaveAttribute("data-zoom", "1");
		expect(await offset([400, 300])).toEqual(before);

		// A hint that comes while its map is unmounted applies when it mounts.
		await tab("Cave").click();
		await expect(map).toHaveCount(0);
		await hint("Zoom overworld", "1.5");
		await tab("Overworld").click();
		await expect(map).toHaveAttribute("data-zoom", "1.5");

		await noHorizontalScroll(page);
		expect(errors).toEqual([]);
	});

test("a pin's popover lists its visible sections, clears chests and follows the pin", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.addInitScript(() => {
		localStorage.setItem("PARAGLIDE_LOCALE", "en");
	});
	await page.setViewportSize({ width: 1440, height: 900 });
	await page.goto("/?mockRooms=1&mockActive=1");
	await page.getByRole("link", { name: "Gravi_Emerald" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
	const layout = page.locator("[data-layout]");
	const dialog = page.getByRole("dialog");
	const chest = (name: string) => dialog.getByRole("button", { name });
	const label = (section: string) =>
		dialog.locator(`[data-section="${section}"] p`);

	// The split pin: the reachable gate white, the locked vault red (getSectionColor).
	const ruins = layout.getByRole("button", { name: /^Ruins:/ });
	await ruins.click();
	await expect(dialog).toHaveAccessibleName("Ruins");
	await expect(label("Gate")).toHaveCSS("color", "rgb(255, 255, 255)");
	await expect(label("Vault")).toHaveCSS("color", "rgb(210, 32, 32)");
	await expect(chest("Gate, chests left: 1 of 1")).toBeFocused();
	await expect(chest("Gate, chests left: 1 of 1")).toHaveAccessibleDescription(
		"Click clears a chest; right click or Shift+Enter puts one back.",
	);

	// Left clears one, right puts it back; the pin follows.
	await chest("Gate, chests left: 1 of 1").click();
	await expect(chest("Gate, chests left: 0 of 1")).toBeVisible();
	await expect(
		layout.getByRole("button", { name: "Ruins: unreachable" }),
	).toBeVisible();
	await chest("Gate, chests left: 0 of 1").click({ button: "right" });
	await expect(chest("Gate, chests left: 1 of 1")).toBeVisible();
	await chest("Gate, chests left: 1 of 1").click();
	await chest("Vault, chests left: 1 of 1").click();
	await expect(chest("Vault, chests left: 0 of 1")).toBeVisible();
	// Cleared, its title keeps its rule colour (isReachable, not Cleared).
	await expect(label("Vault")).toHaveCSS("color", "rgb(210, 32, 32)");
	await expect(
		layout.getByRole("button", { name: "Ruins: all checked" }),
	).toBeVisible();
	expect((await pinFills(page))["Overworld/Ruins"]).toEqual(["#3f3f3f"]);
	await page.keyboard.press("Escape");
	await expect(dialog).toHaveCount(0);
	await expect(ruins).toBeFocused();

	// The tower shows its `ref` target's chests; its hidden section is not listed.
	await layout.getByRole("button", { name: /^Tower:/ }).click();
	await expect(dialog).toHaveAccessibleName("Tower");
	await expect(chest("Chest, chests left: 2 of 2")).toBeVisible();
	await expect(label("Chest")).toHaveCSS("color", "rgb(210, 32, 32)");
	await expect(dialog.locator('[data-section="Secret"]')).toHaveCount(0);
	// An outside click closes it.
	await page.mouse.click(5, 5);
	await expect(dialog).toHaveCount(0);

	// Keyboard only: open the hut, clear its bed, click its hosted key, close.
	const hut = layout.getByRole("button", { name: /^Hut:/ });
	await hut.focus();
	await page.keyboard.press("Enter");
	await expect(dialog).toHaveAccessibleName("Hut");
	await expect(chest("Bed, chests left: 1 of 1")).toBeFocused();
	await page.keyboard.press("Enter");
	await expect(chest("Bed, chests left: 0 of 1")).toBeFocused();
	// Its opened image is missing from the pack: the default chest, like PopTracker.
	await expect(chest("Bed, chests left: 0 of 1").locator("img")).toHaveCount(0);
	await expect(chest("Bed, chests left: 0 of 1").locator("svg")).toHaveCount(1);
	await page.keyboard.press("Shift+Enter");
	await expect(chest("Bed, chests left: 1 of 1")).toBeFocused();
	const key = dialog.getByRole("button", { name: /^Old Key/ });
	await expect(key.locator("img")).toHaveCSS(
		"filter",
		"grayscale(1) brightness(0.667)",
	);
	await page.keyboard.press("Tab");
	await expect(key).toBeFocused();
	await page.keyboard.press("Enter");
	await expect(key.locator("img")).toHaveCSS("filter", "none");
	await expect(key).toHaveAccessibleName("Old Key, set manually");
	// The shelf's pack chest image with its count; the bed's default lucide chest without one.
	const shelf = chest("Shelf, chests left: 3 of 3");
	await expect(shelf.locator("img")).toHaveCount(1);
	await expect(shelf).toHaveText("3");
	await expect(chest("Bed, chests left: 1 of 1").locator("svg")).toHaveCount(1);
	await expect(chest("Bed, chests left: 1 of 1")).toHaveText("");
	await page.keyboard.press("Escape");
	await expect(dialog).toHaveCount(0);
	await expect(hut).toBeFocused();

	// Zoomed with the popover open: it stays beside its pin, inside the viewport.
	for (const size of [
		{ width: 1440, height: 900 },
		{ width: 900, height: 700 },
	]) {
		await page.setViewportSize(size);
		await expect(hut).toBeFocused();
		await page.keyboard.press("Enter");
		await expect(dialog).toBeVisible();
		const map = await layout
			.getByRole("group", { name: "overworld" })
			.boundingBox();
		if (!map) throw new Error("not laid out");
		await page.mouse.move(map.x + 10, map.y + 10);
		for (let i = 0; i < 3; i++) await page.mouse.wheel(0, -100);
		await expect(
			layout.getByRole("group", { name: "overworld" }),
		).toHaveAttribute("data-zoom", String(1.25 ** 3));
		await expect
			.poll(async () => {
				const [d, p] = [await dialog.boundingBox(), await hut.boundingBox()];
				if (!d || !p) return false;
				// Playwright's pin box takes in its stroke; the popover goes by the geometry.
				const beside =
					Math.abs(d.x - (p.x + p.width + 8)) <= 5 ||
					Math.abs(d.x + d.width - (p.x - 8)) <= 5;
				const level =
					Math.abs(d.y - p.y) <= 5 || d.y + d.height >= size.height - 8;
				const inside =
					d.x >= 0 &&
					d.y >= 0 &&
					d.x + d.width <= size.width &&
					d.y + d.height <= size.height;
				return beside && level && inside;
			})
			.toBe(true);
		await page.keyboard.press("Escape");
		await expect(hut).toBeFocused();
		await page.keyboard.press("0");
	}

	// The clicks persist.
	await page.reload();
	await expect(
		layout.getByRole("button", { name: "Ruins: all checked" }),
	).toBeVisible();
	await layout.getByRole("button", { name: /^Ruins:/ }).click();
	await expect(chest("Gate, chests left: 0 of 1")).toBeVisible();
	await expect(chest("Vault, chests left: 0 of 1")).toBeVisible();

	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

for (const [width, height] of [
	[1440, 900],
	[900, 700],
]) {
	test(`pack settings swap the layout and reset restores the AP data (${width}×${height})`, async ({
		page,
	}) => {
		const errors = trackErrors(page);
		await page.addInitScript(() => {
			if (!localStorage.getItem("PARAGLIDE_LOCALE"))
				localStorage.setItem("PARAGLIDE_LOCALE", "en");
		});
		await page.setViewportSize({ width, height });
		await page.goto("/?mockRooms=1&mockActive=1");
		await page.getByRole("link", { name: "Gravi_Emerald" }).click();
		await expect(page).toHaveURL(/\/room\/room-1\/slot\/Gravi_Emerald/);
		const layout = page.locator("[data-layout]");
		const calls = (cmd: string) =>
			page.evaluate(
				(cmd) =>
					(window as unknown as Mock).__mockIpcCalls.filter(
						(c) => c.cmd === cmd,
					).length,
				cmd,
			);
		const reset = page.getByRole("button", { name: "Reset to AP data" });
		await expect(reset).toBeDisabled();
		await expect(reset).toHaveAccessibleDescription("Manual changes: 0");
		await expect.poll(() => calls("get_pack_ui")).toBe(1);

		// The option swaps the layout: a new ui_rev, fetched once.
		const open = page.getByRole("button", { name: "Pack settings" });
		await open.click();
		const settings = page.getByRole("dialog", { name: "Pack settings" });
		await expect(settings).toBeVisible();
		await expect(
			settings.getByRole("button", { name: "Close the pack settings" }),
		).toBeFocused();
		await expect(layout.getByText("Hard Mode")).toHaveCount(0);
		await settings.getByRole("button", { name: "Hard Mode" }).click();
		await expect(
			settings.getByRole("button", { name: "Hard Mode, set manually" }),
		).toBeVisible();
		await expect(layout.getByText("Hard Mode", { exact: true })).toBeVisible();
		await expect.poll(() => calls("get_pack_ui")).toBe(2);
		await page.keyboard.press("Escape");
		await expect(settings).toHaveCount(0);
		await expect(open).toBeFocused();
		// It also shows the tower's secret section.
		await layout.getByRole("button", { name: /^Tower:/ }).click();
		const popover = page.getByRole("dialog", { name: "Tower" });
		await expect(popover.locator('[data-section="Secret"]')).toHaveCount(1);
		await page.keyboard.press("Escape");

		// An item and a chest: three overrides.
		await layout.getByRole("button", { name: "Lantern" }).click();
		await layout.getByRole("button", { name: /^Hut:/ }).click();
		await page
			.getByRole("dialog", { name: "Hut" })
			.getByRole("button", { name: "Bed, chests left: 1 of 1" })
			.click();
		await page.keyboard.press("Escape");
		await expect(reset).toBeEnabled();
		await expect(reset).toHaveAccessibleDescription("Manual changes: 3");

		// Cancel changes nothing.
		const confirm = page.getByRole("dialog", { name: "Reset to AP data?" });
		await reset.click();
		await expect(confirm).toBeVisible();
		await expect(confirm).toHaveAccessibleDescription(/\(3\)/);
		await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
		await confirm.getByRole("button", { name: "Cancel" }).click();
		await expect(confirm).toHaveCount(0);
		await expect(reset).toBeFocused();
		await expect(reset).toHaveAccessibleDescription("Manual changes: 3");
		expect(await calls("reset_overrides")).toBe(0);

		// Hinted, then moved by the user: the reset re-applies no hint, the view stays.
		await page.evaluate(() => {
			const w = window as unknown as Mock;
			w.__mockHint("ActivateTab", "Cave");
			w.__mockHint("Zoom overworld", "2");
		});
		await tick(page);
		const tab = (name: string) => layout.getByRole("tab", { name });
		await expect(tab("Cave")).toHaveAttribute("aria-selected", "true");
		await tab("Overworld").click();
		const map = layout.getByRole("group", { name: "overworld" });
		await expect(map).toHaveAttribute("data-zoom", "2");
		await expect(map.locator("image")).toBeVisible();
		await map.focus();
		await page.keyboard.press("+");
		await expect(map).toHaveAttribute("data-zoom", "2.5");

		// Confirm restores the seed.
		await reset.click();
		await confirm.getByRole("button", { name: "Reset", exact: true }).click();
		// Said once the state has no overrides; focus waits there, not on the disabled button.
		const done = page
			.getByRole("status")
			.filter({ hasText: "Manual changes cleared" });
		await expect(done).toBeVisible();
		await expect(done).toBeFocused();
		await expect(reset).toBeDisabled();
		await expect(reset).toHaveAccessibleDescription("Manual changes: 0");
		await expect(layout.getByText("Hard Mode")).toHaveCount(0);
		await expect(layout.locator("[data-overridden]")).toHaveCount(0);
		await expect(
			layout.getByRole("button", { name: "Lantern" }).locator("img"),
		).toHaveCSS("filter", "grayscale(1) brightness(0.667)");
		expect(await calls("reset_overrides")).toBe(1);
		await expect.poll(() => calls("get_pack_ui")).toBe(3);
		await tick(page);
		await expect(tab("Overworld")).toHaveAttribute("aria-selected", "true");
		await expect(map).toHaveAttribute("data-zoom", "2.5");
		await noHorizontalScroll(page);

		// French labels.
		await page.getByRole("button", { name: "FR", exact: true }).click();
		await expect(
			page.getByRole("button", { name: "Revenir aux données AP" }),
		).toHaveAccessibleDescription("Modifications manuelles : 0");
		await page.getByRole("button", { name: "Réglages du pack" }).click();
		await expect(
			page.getByRole("dialog", { name: "Réglages du pack" }),
		).toBeVisible();
		await page.keyboard.press("Escape");
		expect(errors).toEqual([]);
	});
}
