import { expect, type Page, test } from "@playwright/test";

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
			() => document.documentElement.scrollWidth <= window.innerWidth,
		),
	).toBe(true);
}

const log = (page: Page) => page.getByRole("log");
const lines = (page: Page) => log(page).getByRole("listitem");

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
}, info) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1");

	const panel = page.getByRole("region", { name: "Room chat" });
	await expect(panel).toContainText("Gravi_Emerald · Connected");
	await expect(log(page)).toHaveAccessibleName("Room chat");
	for (const kind of SEEDED)
		await expect(
			log(page).locator(`li[data-kind="${kind}"]`).first(),
		).toBeVisible();

	const surf = lines(page)
		.filter({ hasText: "Ash sent Surf" })
		.getByText("Surf", { exact: false })
		.first();
	await expect(surf).toHaveClass(/text-violet-700/);
	await expect(surf).toHaveAttribute("title", "progression");
	await expect(surf).toHaveText("Surf (progression)");
	const line = lines(page).filter({ hasText: "Ash sent Surf" });
	await expect(line.getByText("Ash", { exact: true })).toHaveClass(
		/text-amber-700/,
	);
	await expect(line.getByText("Gravi_Emerald", { exact: true })).toHaveClass(
		/text-fuchsia-700/,
	);
	await expect(line.getByText("Route 110")).toHaveClass(/text-emerald-700/);
	await expect(line.locator("time")).toHaveAttribute("title", /\d/);
	await expect(log(page).getByText("Misery Mire")).toHaveClass(/text-sky-700/);

	// Ticks append at the bottom.
	const before = await lines(page).count();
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
			await ipc.invoke("send_chat", { text: `filler ${i}` });
	});
	await expect(lines(page).last()).toContainText(/filler 39|Rupee/);
	expect(
		await log(page).evaluate((el) => el.scrollHeight > el.clientHeight * 1.5),
	).toBe(true);
	await expect.poll(() => fromBottom(page)).toBeLessThanOrEqual(1);

	// Scrolled up: new lines don't move the view.
	await log(page).evaluate((el) => {
		el.scrollTop = 0;
	});
	const count = await lines(page).count();
	await expect.poll(() => lines(page).count()).toBeGreaterThan(count);
	expect(await log(page).evaluate((el) => el.scrollTop)).toBe(0);

	// Back at the bottom: it follows again.
	await log(page).evaluate((el) => {
		el.scrollTop = el.scrollHeight;
	});
	const again = await lines(page).count();
	await expect.poll(() => lines(page).count()).toBeGreaterThan(again);
	expect(await fromBottom(page)).toBeLessThanOrEqual(1);

	// Right of the table from 1100 px, below it under that.
	const table = await page.getByRole("table").boundingBox();
	const box = await panel.boundingBox();
	if (!table || !box) throw new Error("table or panel not laid out");
	if (info.project.name === "desktop")
		expect(box.x).toBeGreaterThanOrEqual(table.x + table.width);
	else expect(box.y).toBeGreaterThanOrEqual(table.y + table.height);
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
	/\b(Room chat|No messages yet|Chat unavailable|Connected|useful|trap|filler)\b/;

test("French chat panel", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1");
	const panel = page.getByRole("region", { name: "Discussion de la salle" });
	await expect(panel).toContainText("Gravi_Emerald · Connecté");
	await expect(log(page)).toHaveAccessibleName("Discussion de la salle");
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
			el.querySelector("h3")?.parentElement?.textContent ?? "",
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
		page.getByRole("region", { name: "Discussion de la salle" }),
	).toContainText("Discussion indisponible");
	expect(errors).toEqual([]);
});
