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
	await expect(
		page.getByRole("tabpanel").locator("[data-layout]"),
	).toBeAttached();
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
