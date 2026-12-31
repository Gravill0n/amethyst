import { expect, type Page, test } from "@playwright/test";

type Reply = { ok?: unknown; error?: unknown };
type MockWindow = {
	__mockIpcCalls: { cmd: string; args: unknown }[];
	__mockInstallTracker: () => void;
	__TAURI_INTERNALS__: {
		invoke: (cmd: string, ...rest: unknown[]) => Promise<unknown>;
	};
	/** Ends the call held by `hold`. */
	__end: (reply: Reply) => void;
};

const APPIMAGE =
	"/home/player/Applications/Archipelago_0.6.8_linux-x86_64.AppImage";
const WORLDS = "/home/player/.local/share/Archipelago/worlds";
const PLAYERS = "/home/player/.local/share/Archipelago/Players";

function trackErrors(page: Page) {
	const errors: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error") errors.push(msg.text());
	});
	page.on("pageerror", (err) => errors.push(err.message));
	return errors;
}

async function open(page: Page, setup: string, locale: "en" | "fr" = "en") {
	await page.addInitScript((l) => {
		// Only at first, so the language switch still works.
		if (!localStorage.getItem("PARAGLIDE_LOCALE"))
			localStorage.setItem("PARAGLIDE_LOCALE", l);
	}, locale);
	await page.goto(`/?mockSetup=${setup}`);
	await page
		.getByRole("navigation")
		.getByRole("link", { name: locale === "en" ? "Settings" : "Réglages" })
		.click();
	await expect(page.getByRole("heading", { level: 1 })).toHaveText(
		locale === "en" ? "Settings" : "Réglages",
	);
}

const main = (page: Page) => page.getByRole("main");
const status = (page: Page) => main(page).getByRole("status");
const row = (page: Page, name: string) =>
	main(page).getByRole("listitem", { name, exact: true });
const button = (page: Page, name: string) =>
	main(page).getByRole("button", { name, exact: true });

/** The arguments of every `cmd` this page load sent. */
const calls = (page: Page, cmd: string) =>
	page.evaluate(
		(c) =>
			(window as unknown as MockWindow).__mockIpcCalls
				.filter((x) => x.cmd === c)
				.map((x) => x.args),
		cmd,
	);

/** Makes `cmd` wait for `end`; the mock's log still gets every call. */
const hold = (page: Page, cmd: string) =>
	page.evaluate((held) => {
		const w = window as unknown as MockWindow;
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (c, ...rest) => {
			if (c !== held) return invoke(c, ...rest);
			w.__mockIpcCalls.push({ cmd: c, args: rest[0] });
			const reply = await new Promise<Reply>((end) => {
				w.__end = end;
			});
			if (reply.error) throw reply.error;
			return reply.ok;
		};
	}, cmd);
const end = (page: Page, reply: Reply) =>
	page.evaluate((r) => (window as unknown as MockWindow).__end(r), reply);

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

test("a found Archipelago is set up with one click, then only the tracker is missing", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await open(page, "found");
	await expect(status(page)).toHaveText("Logic isn't set up yet.");
	const archipelago = row(page, "Archipelago");
	await expect(archipelago).toContainText(APPIMAGE);
	await expect(archipelago).toContainText("Version 0.6.8");
	await expect(archipelago).toContainText("Found on this computer.");
	const helper = row(page, "Amethyst helper");
	await expect(helper).toContainText("Not installed");
	// What is written, and where, belongs to the button.
	await expect(button(page, "Set up")).toHaveAccessibleDescription(
		new RegExp(`one file, amethyst_helper\\.apworld.*${WORLDS}`),
	);
	await expect(row(page, "Universal Tracker")).toContainText(WORLDS);
	const apworlds = row(page, "Custom apworlds");
	await expect(apworlds).toContainText(WORLDS);
	await expect(apworlds).toContainText("27 found");
	await expect(row(page, "Player YAMLs")).toContainText(PLAYERS);
	await expect(row(page, "Player YAMLs")).toContainText("None found");
	// Archipelago decides where these two are.
	for (const name of ["Custom apworlds", "Player YAMLs"])
		await expect(row(page, name).getByRole("button")).toHaveCount(0);
	await noHorizontalScroll(page);
	expect(await calls(page, "set_up_helper")).toEqual([]);

	await button(page, "Set up").focus();
	await page.keyboard.press("Enter");
	await expect(status(page)).toHaveText(
		"Universal Tracker is missing: there is no logic without it.",
	);
	await expect(status(page)).toBeFocused();
	await expect(helper.getByText("Installed", { exact: true })).toBeVisible();
	await expect(button(page, "Set up")).toHaveCount(0);
	await expect(archipelago).not.toContainText("Found on this computer.");
	expect(await calls(page, "set_up_helper")).toEqual([{ path: APPIMAGE }]);

	await page.reload();
	await expect(helper.getByText("Installed", { exact: true })).toBeVisible();
	await expect(row(page, "Universal Tracker")).toContainText("Not installed");

	await page.evaluate(() =>
		(window as unknown as MockWindow).__mockInstallTracker(),
	);
	await button(page, "Check again").focus();
	await page.keyboard.press("Enter");
	await expect(status(page)).toHaveText("Logic is ready.");
	await expect(apworlds).toContainText("28 found");
	await expect(button(page, "Check again")).toBeFocused();
	expect(errors).toEqual([]);
});

test("with no Archipelago found, the user chooses it", async ({ page }) => {
	const errors = trackErrors(page);
	await open(page, "none");
	await expect(status(page)).toContainText("Archipelago wasn't found");
	await expect(
		page.getByRole("region", { name: "Logic" }).getByRole("listitem"),
	).toHaveCount(1);
	await expect(row(page, "Archipelago")).toContainText("Not found");
	await expect(button(page, "Set up")).toHaveCount(0);

	await button(page, "Choose Archipelago…").focus();
	await page.keyboard.press("Enter");
	await expect(row(page, "Archipelago")).toContainText(APPIMAGE);
	await expect(row(page, "Archipelago")).not.toContainText("Found on");
	await expect(status(page)).toHaveText("Logic isn't set up yet.");
	await expect(button(page, "Set up")).toBeVisible();
	await expect(button(page, "Change Archipelago")).toBeFocused();
	expect(errors).toEqual([]);
});

test("an outdated helper is updated", async ({ page }) => {
	await open(page, "outdated");
	await expect(status(page)).toContainText("must be updated");
	await expect(row(page, "Amethyst helper")).toContainText("Outdated");
	await expect(button(page, "Update")).toHaveAccessibleDescription(
		new RegExp(`replaces one file, amethyst_helper\\.apworld.*${WORLDS}`),
	);
	await button(page, "Update").click();
	await expect(status(page)).toHaveText("Logic is ready.");
});

test("a missing tracker is reported, and nothing is when all is ready", async ({
	page,
}) => {
	await open(page, "no_tracker");
	await expect(status(page)).toContainText("Universal Tracker is missing");
	await expect(button(page, "Set up")).toHaveCount(0);

	await open(page, "ready");
	await expect(status(page)).toHaveText("Logic is ready.");
	await expect(main(page).getByText("Installed", { exact: true })).toHaveCount(
		2,
	);
	await expect(main(page).getByText("Not installed")).toHaveCount(0);
	await expect(row(page, "Custom apworlds")).toContainText("28 found");
	await expect(row(page, "Player YAMLs")).toContainText("8 found");
});

test("a refused file and a failed set-up are announced, and the buttons still work", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await page.goto("/settings?mockRooms=1&mockActive=1&mockSetup=error");
	const alert = main(page).getByRole("alert");
	await button(page, "Choose Archipelago…").click();
	await expect(alert).toContainText("ArchipelagoLauncher");
	await expect(row(page, "Archipelago")).toContainText(APPIMAGE);
	for (const name of ["Custom apworlds", "Player YAMLs"]) {
		await expect(row(page, name)).toContainText("None found");
		await expect(row(page, name)).toContainText("Amethyst can't read it");
	}

	// Scrolled to the end, where a small window no longer shows the top of the page.
	await row(page, "Player YAMLs").scrollIntoViewIfNeeded();
	await button(page, "Set up").focus();
	await page.keyboard.press("Enter");
	await expect(alert).toHaveText(
		"Could not write amethyst_helper.apworld to the worlds folder: Permission denied (os error 13)",
	);
	await expect(alert).toBeInViewport({ ratio: 1 });
	await expect(button(page, "Set up")).toBeFocused();
	await button(page, "Set up").click();
	await expect(alert).toBeVisible();
	expect(await calls(page, "set_up_helper")).toHaveLength(2);
	expect(errors).toEqual([]);
});

test("one action at a time: no second call while the dialog is open, and cancelling changes nothing", async ({
	page,
}) => {
	await open(page, "found");
	await hold(page, "choose_archipelago");
	const before = await main(page).textContent();
	const choose = button(page, "Choose Archipelago…");
	await choose.focus();
	await page.keyboard.press("Enter");
	await expect(choose).toBeDisabled();
	await page.keyboard.press("Enter");
	await button(page, "Set up").dispatchEvent("click");
	expect(await calls(page, "choose_archipelago")).toHaveLength(1);
	expect(await calls(page, "set_up_helper")).toHaveLength(0);

	// Cancelled: Rust answers with the current state.
	const [current] = await page.evaluate(async () => [
		await (window as unknown as MockWindow).__TAURI_INTERNALS__.invoke(
			"get_logic_setup",
		),
	]);
	await end(page, { ok: current });
	await expect(choose).toBeEnabled();
	await expect(choose).toBeFocused();
	expect(await main(page).textContent()).toBe(before);
});

test("an Archipelago that changed meanwhile is shown again before any set-up, however long its path", async ({
	page,
}) => {
	await open(page, "found");
	const folder = `/home/player/${"a-very-long-folder-name-".repeat(12)}`;
	const path = `${folder}/Archipelago_0.6.9_linux-x86_64.AppImage`;
	await hold(page, "set_up_helper");
	await button(page, "Set up").click();
	await hold(page, "get_logic_setup");
	// `hold` keeps one `__end`: the set-up's, until the reload asks for its own.
	await end(page, { error: { kind: "Changed" } });
	await expect
		.poll(async () => (await calls(page, "get_logic_setup")).length)
		.toBeGreaterThan(1);
	await end(page, {
		ok: {
			path,
			version: null,
			chosen: false,
			worlds: `${folder}/worlds`,
			helper: "Missing",
			tracker: false,
			apworlds: 1,
			players: `${folder}/Players`,
			yamls: 0,
		},
	});
	await expect(main(page).getByRole("alert")).toContainText(
		"Nothing was written",
	);
	await expect(row(page, "Archipelago")).toContainText(path);
	await expect(row(page, "Archipelago")).not.toContainText("Version");
	await expect(button(page, "Set up")).toBeEnabled();
	await noHorizontalScroll(page);
	const box = await main(page).boundingBox();
	for (const code of await main(page).locator("code").all()) {
		const c = await code.boundingBox();
		expect((c?.x ?? 0) + (c?.width ?? 0)).toBeLessThanOrEqual(
			(box?.x ?? 0) + (box?.width ?? 0),
		);
	}
});

test("the focus isn't lost when a refused set-up takes its button away", async ({
	page,
}) => {
	await open(page, "found");
	await hold(page, "set_up_helper");
	await button(page, "Set up").focus();
	await page.keyboard.press("Enter");
	await hold(page, "get_logic_setup");
	await end(page, { error: { kind: "Changed" } });
	await expect
		.poll(async () => (await calls(page, "get_logic_setup")).length)
		.toBeGreaterThan(1);
	// Archipelago is gone.
	await end(page, { ok: null });
	await expect(main(page).getByRole("alert")).toContainText(
		"Nothing was written",
	);
	await expect(button(page, "Set up")).toHaveCount(0);
	await expect(status(page)).toBeFocused();
});

test("a row's button is beside its text, or under it in a tight column", async ({
	page,
}) => {
	// The chat, there with a room, makes the column tight.
	await page.goto("/settings?mockRooms=1&mockActive=1&mockSetup=found");
	await expect(button(page, "Set up")).toBeVisible();
	await page.evaluate(() => document.fonts.ready);
	const tight = (page.viewportSize()?.width ?? 0) < 1080;
	for (const [name, label] of [
		["Archipelago", "Choose Archipelago…"],
		["Amethyst helper", "Set up"],
	]) {
		const text = await row(page, name).locator("p").last().boundingBox();
		const box = await button(page, label).boundingBox();
		if (!text || !box) throw new Error(name);
		expect(box.y >= text.y + text.height).toBe(tight);
	}
});

test("Back returns to the page Settings was opened from", async ({ page }) => {
	await page.goto("/?mockRooms=1&mockActive=1");
	await expect(page).toHaveURL(/\/room\/room-1$/);
	const link = page.getByRole("link", { name: "Settings" });
	await link.click();
	await expect(link).toHaveAttribute("aria-current", "page");
	await page.getByRole("banner").getByLabel("Back").click();
	await expect(page).toHaveURL(/\/room\/room-1$/);
});

test("Show shortcuts opens the list, and closing it gives the focus back", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await open(page, "ready");
	const show = button(page, "Show shortcuts");
	await show.click();
	const list = page.getByRole("dialog", { name: "Keyboard shortcuts" });
	await expect(list).toBeVisible();
	await page.keyboard.press("Escape");
	await expect(list).toBeHidden();
	await expect(show).toBeFocused();

	await page.keyboard.press("Enter");
	await list.getByRole("button", { name: "Close" }).click();
	await expect(list).toBeHidden();
	await expect(show).toBeFocused();
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});

test("the page is in French", async ({ page }) => {
	const errors = trackErrors(page);
	await open(page, "error", "fr");
	await expect(status(page)).toHaveText(
		"La logique n'est pas encore configurée.",
	);
	await expect(row(page, "Assistant Amethyst")).toContainText("Non installé");
	await expect(button(page, "Configurer")).toHaveAccessibleDescription(
		/un seul fichier, amethyst_helper\.apworld/,
	);
	await button(page, "Choisir Archipelago…").click();
	await expect(main(page).getByRole("alert")).toContainText(
		"Ce fichier ne convient pas.",
	);
	await expect(button(page, "Vérifier à nouveau")).toBeVisible();
	await expect(row(page, "Apworlds ajoutés")).toContainText("Aucun trouvé");
	await expect(row(page, "YAML des joueurs")).toContainText(
		"Ce dossier n'existe pas encore",
	);
	await expect(main(page)).not.toContainText(
		/worlds folder|Installed|Settings|Logic\b|helper\b(?!\.)/,
	);
	await noHorizontalScroll(page);
	expect(errors).toEqual([]);
});
