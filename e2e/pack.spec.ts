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
	await page.getByRole("button", { name: "FR" }).click();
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
	await page.getByRole("button", { name: "EN" }).click();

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
	await expect(layout.getByRole("img", { name: "overworld" })).toBeVisible();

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
	await expect(layout.getByRole("img", { name: "cave" })).toBeVisible();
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
