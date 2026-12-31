import { expect, test } from "@playwright/test";

// The app is dark whatever the system asks for.
test.use({ colorScheme: "light" });

const ROUTES = [
	"/",
	"/rooms/new",
	"/room/room-1",
	"/room/room-1/edit",
	"/room/room-1/slot/Gravi_Emerald",
	"/room/room-1/hints",
	"/settings",
];

test("the document is dark before any script or stylesheet", async ({
	request,
}) => {
	const html = await (await request.get("/")).text();
	expect(html).toContain('<meta name="color-scheme" content="dark" />');
});

for (const path of ROUTES)
	test(`${path} is dark, with no light surface`, async ({ page }) => {
		const errors: string[] = [];
		page.on("pageerror", (e) => errors.push(e.message));
		page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
		await page.goto(`${path}?mockRooms=2&mockActive=1`);
		await expect(page.getByRole("main")).toBeVisible();
		await expect(page.getByRole("alert")).toHaveCount(0);
		if (path === "/") {
			await page.getByRole("link", { name: /switch room$/ }).click();
			await page.getByRole("button", { name: "Delete Room 1" }).click();
			await expect(page.getByRole("dialog")).toBeVisible();
		}
		await expect(page.locator("body")).toHaveCSS(
			"background-color",
			"rgb(34, 28, 51)",
		);
		await expect(page.locator("html")).toHaveCSS("color-scheme", "dark");

		// Drawn on a canvas, so that any CSS colour syntax reads as RGBA.
		const light = await page.evaluate(() => {
			const ctx = document
				.createElement("canvas")
				.getContext("2d", { willReadFrequently: true });
			if (!ctx) throw new Error("no canvas");
			return [...document.querySelectorAll("body *")]
				.filter((el) => {
					ctx.clearRect(0, 0, 1, 1);
					ctx.fillStyle = getComputedStyle(el).backgroundColor;
					ctx.fillRect(0, 0, 1, 1);
					const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data;
					return a > 0 && Math.min(r, g, b) > 170;
				})
				.map((el) => el.outerHTML.slice(0, 120));
		});
		expect(light).toEqual([]);
		expect(errors).toEqual([]);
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
