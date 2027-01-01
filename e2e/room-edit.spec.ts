import { expect, type Page, test } from "@playwright/test";
import { hold } from "./hold.ts";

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

type Call = {
	cmd: string;
	args: { id: string; input: Record<string, unknown> };
};

const mockCalls = (page: Page) =>
	page.evaluate(
		() => (window as unknown as { __mockIpcCalls: Call[] }).__mockIpcCalls,
	);

async function updateCalls(page: Page) {
	const calls = await mockCalls(page);
	return calls.filter((c) => c.cmd === "update_room").map((c) => c.args);
}

/** The checks and saves sent, in order. */
async function sent(page: Page) {
	const calls = await mockCalls(page);
	return calls.map((c) => c.cmd).filter((c) => /^(probe|update)_room$/.test(c));
}

/** Makes `probe_room` fail with `error`, or find only the first `players` ones. */
const probeGives = (page: Page, answer: { error?: string; players?: number }) =>
	page.evaluate(({ error, players }) => {
		const w = window as unknown as {
			__TAURI_INTERNALS__: {
				invoke: (cmd: string, ...rest: unknown[]) => Promise<unknown>;
			};
		};
		const { invoke } = w.__TAURI_INTERNALS__;
		w.__TAURI_INTERNALS__.invoke = async (cmd, ...rest) => {
			const res = await invoke(cmd, ...rest);
			if (cmd !== "probe_room") return res;
			if (error) throw { kind: error };
			const room = res as { slots: unknown[] };
			return { ...room, slots: room.slots.slice(0, players) };
		};
	}, answer);

const removeButton = (page: Page) =>
	page.getByRole("button", { name: "Remove saved password" });
/** The other players are behind a disclosure. */
const showOthers = (page: Page) =>
	page.getByText("Show the 10 other players").click();

test("edit from the list: rename and re-tick slots without a check", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2");

	// Room 2 has no password: nothing to remove.
	await page.getByRole("link", { name: "Edit Room 2" }).click();
	await expect(
		page.getByRole("heading", { name: "Edit Room 2" }),
	).toBeVisible();
	await expect(removeButton(page)).toHaveCount(0);
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");

	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/edit$/);
	const password = page.getByLabel("Password (optional)");
	await expect(password).toHaveValue("");
	await expect(password).toHaveAttribute("placeholder", "Unchanged");
	await expect(password).toHaveAttribute("type", "password");
	await expect(removeButton(page)).toBeVisible();
	await expect(page.getByLabel("Server", { exact: true })).toHaveValue(
		"archipelago.gg:38280",
	);
	await expect(
		page.getByRole("checkbox", { name: /Gravi_Emerald/ }),
	).toBeChecked();
	await expect(
		page.getByRole("checkbox", { name: /Gravi_Zelda/ }),
	).toBeChecked();

	await page.getByLabel("Room name (optional)").fill("Renamed");
	await page.getByRole("checkbox", { name: /Gravi_Zelda/ }).uncheck();
	await showOthers(page);
	await page.getByRole("checkbox", { name: /^Ash/ }).check();
	await page.getByRole("button", { name: "Save changes" }).click();

	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(page.getByRole("listitem", { name: "Renamed" })).toBeVisible();
	const [call] = await updateCalls(page);
	expect(call.id).toBe("room-1");
	expect(call.input).toMatchObject({
		name: "Renamed",
		server: "archipelago.gg:38280",
		password: { kind: "Keep" },
		my_slots: ["Gravi_Emerald", "Ash"],
	});
	expect(await sent(page)).toEqual(["update_room"]);
	expect(errors).toEqual([]);
});

test("edit from the password banner: a new server is checked, Clear, then Set with no keyring", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/edit$/);

	const save = page.getByRole("button", { name: "Save changes" });
	const server = page.getByLabel("Server", { exact: true });
	await page.getByRole("checkbox", { name: /Gravi_Zelda/ }).uncheck();
	await showOthers(page);
	await page.getByRole("checkbox", { name: /^Ash/ }).check();
	await server.fill("archipelago.gg:40000");
	await save.click();

	await expect(page).toHaveURL(/\/room\/room-1$/);
	expect(await sent(page)).toEqual(["probe_room", "update_room"]);
	const rowheaders = page.getByRole("rowheader");
	await expect(rowheaders.nth(0)).toContainText("Ash");
	await expect(rowheaders.nth(1)).toContainText("Gravi_Emerald");
	await expect(rowheaders.nth(2)).not.toContainText("Gravi_Zelda");

	// Remove the saved password.
	await page.getByRole("link", { name: "Edit room" }).click();
	const remove = removeButton(page);
	const password = page.getByLabel("Password (optional)");
	await password.fill("x");
	await expect(remove).toBeDisabled();
	await password.fill("");
	await remove.click();
	await expect(password).toBeDisabled();
	await expect(password).toHaveAttribute(
		"placeholder",
		"Removed when you save",
	);
	// It can be taken back.
	await page.getByRole("button", { name: "Keep saved password" }).click();
	await expect(password).toBeEnabled();
	await expect(password).toHaveAttribute("placeholder", "Unchanged");
	await remove.click();
	await save.click();
	await expect(page).toHaveURL(/\/room\/room-1$/);

	// A new password with no keyring: nothing is saved.
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(remove).toHaveCount(0);
	await password.fill("nokeyring");
	await save.click();
	await expect(password).toHaveAccessibleDescription(
		/^No system keyring available/,
	);
	await expect(password).toBeFocused();
	await expect(page).toHaveURL(/\/room\/room-1\/edit/);
	await page.getByRole("button", { name: "Cancel" }).click();
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(remove).toHaveCount(0);

	const probes = (await mockCalls(page)).filter((c) => c.cmd === "probe_room");
	expect(probes.map((c) => c.args)).toEqual([
		// Rust checks with the saved password, which never comes here.
		{
			server: "archipelago.gg:40000",
			password: "",
			slot: "Gravi_Emerald",
			room_id: "room-1",
		},
		// No room: checked without the password that goes.
		{ server: "archipelago.gg:40000", password: "", slot: "Gravi_Emerald" },
		{
			server: "archipelago.gg:40000",
			password: "nokeyring",
			slot: "Gravi_Emerald",
			room_id: "room-1",
		},
	]);
	const calls = await updateCalls(page);
	expect(calls.map((c) => c.input.password)).toEqual([
		{ kind: "Keep" },
		{ kind: "Clear" },
		{ kind: "Set", detail: "nokeyring" },
	]);
	expect(calls[0].input.server).toBe("archipelago.gg:40000");
	// The checked saves send the seed their check found, for Rust's SeedChanged guard.
	expect(calls.map((c) => c.input.seed_name)).toEqual([
		"SEED1",
		"SEED1",
		"SEED1",
	]);
	expect(errors).toEqual([]);
});

test("a check that finds another seed saves nothing", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/room/room-1/edit?mockRooms=1&mockKnownSlot=othseed");
	const save = page.getByRole("button", { name: "Save changes" });
	const server = page.getByLabel("Server", { exact: true });
	await server.fill("archipelago.gg:40000");
	await save.click();
	await expect(server).toHaveAccessibleDescription(
		/This server hosts a different seed: add it as a new room\.$/,
	);
	await expect(server).toBeFocused();
	await save.click();
	await expect.poll(() => sent(page)).toEqual(["probe_room", "probe_room"]);
	expect(await updateCalls(page)).toEqual([]);
	await expect(page).toHaveURL(/\/edit/);
	expect(errors).toEqual([]);
});

/** The pop-up about the password of room `name`. */
const left = (page: Page, name: string) =>
	page.getByRole("group", { name, exact: true });

test("clearing a password with no keyring saves, and a notification says it is still there", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockNoKeyring=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await removeButton(page).click();
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(left(page, "Room 1")).toContainText(
		"Changes saved, but the old password could not be removed from the system keyring.",
	);
	await expect(page.getByRole("alert")).toHaveCount(0);
	await expect(
		page
			.getByRole("listitem", { name: "Room 1" })
			.getByRole("img", { name: "Password protected" }),
	).toHaveCount(0);
});

test("edit: French pass", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await page.getByRole("link", { name: "Modifier le salon" }).click();
	await expect(
		page.getByRole("heading", { name: "Modifier Room 1" }),
	).toBeVisible();
	await expect(page.getByLabel("Mot de passe (facultatif)")).toHaveAttribute(
		"placeholder",
		"Inchangé",
	);
	await page
		.getByRole("button", { name: "Supprimer le mot de passe enregistré" })
		.click();
	await page
		.getByRole("button", { name: "Garder le mot de passe enregistré" })
		.click();
	await page.getByLabel("Mot de passe (facultatif)").fill("wrong");
	await page.getByRole("button", { name: "Enregistrer" }).click();
	await expect(
		page.getByLabel("Mot de passe (facultatif)"),
	).toHaveAccessibleDescription("Mot de passe incorrect pour ce salon.");
	await page.getByText("Afficher les 10 autres joueurs").click();
	await expect(
		page.getByText("Autres joueurs : une connexion chacun."),
	).toBeVisible();
	await expect(page.locator("main")).not.toContainText(
		/\b(Edit|Show|Unchanged|Remove|Save changes|Cancel|Delete)\b/,
	);
	await page.getByRole("button", { name: "Annuler" }).click();
	await expect(page).toHaveURL(/\/room\/room-1$/);

	await page.goto("/?mockRooms=1");
	await expect(page.getByRole("link", { name: "Modifier Room 1" })).toHaveText(
		"Modifier",
	);
	expect(errors).toEqual([]);
});

test("the room page URL replaces the saved server and sets the tracker", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/room/room-1/edit?mockRooms=1");
	const url = page.getByLabel("Room page link");
	await url.fill("https://archipelago.gg/room/MOCKROOM");
	await url.blur();
	await expect(page.getByLabel("Server", { exact: true })).toHaveValue(
		"archipelago.gg:38282",
	);
	await expect(page.getByText("Filled from the room page.")).toBeVisible();
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(page).toHaveURL(/\/$/);
	const [call] = await updateCalls(page);
	expect(call.input).toMatchObject({
		server: "archipelago.gg:38282",
		web_tracker: { room_id: "MOCKROOM", tracker_id: "MOCKTRACKER" },
	});
	expect(await sent(page)).toEqual(["probe_room", "update_room"]);
	expect(errors).toEqual([]);
});

test("refresh the port from the room page, save", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockWebTracker=1&mockBanner=PasswordRejected",
	);
	await page.getByRole("link", { name: "Edit room" }).click();
	const server = page.getByLabel("Server", { exact: true });
	const save = page.getByRole("button", { name: "Save changes" });
	await expect(server).toHaveValue("archipelago.gg:38280");
	await page.getByRole("button", { name: "Refresh port" }).click();
	await expect(server).toHaveValue("archipelago.gg:38282");
	await expect(page.getByText("Filled from the room page.")).toBeVisible();
	await save.click();

	await expect(page).toHaveURL(/\/room\/room-1$/);
	await expect(
		page.getByRole("heading", { name: "Room overview" }),
	).toBeVisible();
	const [call] = await updateCalls(page);
	expect(call.input.server).toBe("archipelago.gg:38282");
	expect(errors).toEqual([]);
});

test("refresh port: errors, no button without room_id, French", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	const refresh = page.getByRole("button", {
		name: "Refresh port",
	});
	for (const [id, text] of [
		["notfound", "No room or tracker at this address."],
		["offline", "Could not reach the room page."],
		["noport", "The room page shows no port yet"],
	]) {
		await page.goto(
			`/room/room-1/edit?mockRooms=1&mockWebTracker=1&mockRoomId=${id}`,
		);
		await refresh.click();
		await expect(refresh).toHaveAccessibleDescription(new RegExp(text));
		await expect(page.getByLabel("Server", { exact: true })).toHaveValue(
			"archipelago.gg:38280",
		);
	}

	await page.goto(
		"/room/room-1/edit?mockRooms=1&mockWebTracker=1&mockRoomId=none",
	);
	await expect(
		page.getByRole("heading", { name: "Edit Room 1" }),
	).toBeVisible();
	await expect(refresh).toHaveCount(0);
	await page.goto("/room/room-1/edit?mockRooms=1");
	await expect(
		page.getByRole("heading", { name: "Edit Room 1" }),
	).toBeVisible();
	await expect(refresh).toHaveCount(0);

	await page.addInitScript(() =>
		localStorage.setItem("PARAGLIDE_LOCALE", "fr"),
	);
	await page.goto(
		"/room/room-1/edit?mockRooms=1&mockWebTracker=1&mockRoomId=noport",
	);
	const fr = page.getByRole("button", {
		name: "Actualiser le port",
	});
	await fr.click();
	await expect(fr).toHaveAccessibleDescription(
		"La page du salon n'indique pas encore de port : lancez le salon, puis réessayez.",
	);
	expect(errors).toEqual([]);
});

test("a room whose server is down can still be renamed, not moved", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await probeGives(page, { error: "Unreachable" });
	const server = page.getByLabel("Server", { exact: true });
	const save = page.getByRole("button", { name: "Save changes" });
	await server.fill("nope");
	await save.click();
	await expect(server).toHaveAccessibleDescription(/ Enter host:port/);
	expect(await sent(page)).toEqual([]);

	await page.getByLabel("Room name").fill("Renamed");
	await server.fill("archipelago.gg:40000");
	await save.click();
	await expect(server).toHaveAccessibleDescription(
		/ Could not reach the server\./,
	);
	await expect(server).toBeFocused();
	expect(await updateCalls(page)).toEqual([]);

	await server.fill("archipelago.gg:38280");
	await save.click();
	await expect(page.getByRole("listitem", { name: "Renamed" })).toBeVisible();
	expect(await sent(page)).toEqual(["probe_room", "update_room"]);
});

test("the saved password never goes to another server by itself", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	const password = page.getByLabel("Password (optional)");
	const save = page.getByRole("button", { name: "Save changes" });
	await page.getByLabel("Server", { exact: true }).fill("localhost:38281");
	await save.click();
	await expect(password).toHaveAccessibleDescription(
		"This is another server: enter its password, or remove the saved one if it has none.",
	);
	await expect(password).toBeFocused();
	expect(await sent(page)).toEqual([]);

	await password.fill("topsecret");
	const release = await hold(page, "update_room");
	await save.click();
	await expect.poll(() => sent(page)).toEqual(["probe_room", "update_room"]);
	expect(page.url()).not.toContain("topsecret");
	// Its own field has it, nothing else.
	expect(
		await page.evaluate(() => {
			const copy = document.documentElement.cloneNode(true) as HTMLElement;
			copy.querySelector("#password")?.remove();
			return copy.outerHTML;
		}),
	).not.toContain("topsecret");
	expect(
		await page.evaluate(() =>
			JSON.stringify([{ ...localStorage }, { ...sessionStorage }]),
		),
	).not.toContain("topsecret");
	await release();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	expect((await updateCalls(page))[0].input).toMatchObject({
		server: "localhost:38281",
		password: { kind: "Set", detail: "topsecret" },
	});
});

test("one of your games gone from the room: nothing is saved, the new list shows", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await probeGives(page, { players: 1 });
	const save = page.getByRole("button", { name: "Save changes" });
	await page.getByLabel("Server", { exact: true }).fill("archipelago.gg:40000");
	await save.click();
	await expect(page.getByRole("alert")).toHaveText(
		"Nothing was saved. Not in the room at this address: Gravi_Zelda.",
	);
	await expect(page.getByRole("checkbox")).toHaveCount(1);
	expect(await updateCalls(page)).toEqual([]);

	// Nothing ticked: Save says why it does nothing, also on Enter.
	const emerald = page.getByRole("checkbox", { name: /Gravi_Emerald/ });
	await emerald.uncheck();
	await expect(save).toBeDisabled();
	await expect(save).toHaveAccessibleDescription(
		"Tick at least one game to save.",
	);
	await page.getByLabel("Room name").press("Enter");
	expect(await sent(page)).toEqual(["probe_room"]);
	await emerald.check();
	await save.click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	const [call] = await updateCalls(page);
	expect(call.input.my_slots).toEqual(["Gravi_Emerald"]);
	expect(call.input.slots).toHaveLength(1);
	expect(errors).toEqual([]);
});

test("Save waits for the link being read, and keeps it from being lost", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	const link = page.getByLabel("Room page link");
	const save = page.getByRole("button", { name: "Save changes" });
	await link.fill("https://archipelago.gg/room/notfound");
	await link.blur();
	await expect(link).toHaveAccessibleDescription(
		/ No room or tracker at this address\.$/,
	);
	await save.click();
	await expect(link).toBeFocused();
	expect(await sent(page)).toEqual([]);

	const release = await hold(page, "resolve_room_page");
	await link.fill("https://archipelago.gg/room/MOCKROOM");
	await save.click();
	await expect(page.getByRole("button", { name: "Saving…" })).toBeVisible();
	await release();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	expect(await sent(page)).toEqual(["probe_room", "update_room"]);
	expect((await updateCalls(page))[0].input).toMatchObject({
		server: "archipelago.gg:38282",
		web_tracker: { room_id: "MOCKROOM" },
	});
});

test("leaving during a save goes back once, during a check saves nothing", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/settings?mockRooms=1");
	await page.getByRole("link", { name: "Rooms" }).click();
	const edit = page.getByRole("link", { name: "Edit Room 1" });
	const save = page.getByRole("button", { name: "Save changes" });
	const cancel = page.getByRole("button", { name: "Cancel" });
	const onRooms = (u: URL) => u.pathname === "/";

	await edit.click();
	await page.getByLabel("Server", { exact: true }).fill("archipelago.gg:40000");
	const checked = await hold(page, "probe_room");
	await save.click();
	await expect(page.getByRole("button", { name: "Checking…" })).toBeVisible();
	await cancel.click();
	await expect(page).toHaveURL(onRooms);
	await checked();
	await expect.poll(() => sent(page)).toEqual(["probe_room"]);

	await edit.click();
	await page.getByLabel("Room name").fill("Renamed");
	const updated = await hold(page, "update_room");
	await save.click();
	await cancel.click();
	await expect(page).toHaveURL(onRooms);
	await updated();
	await expect(page.getByRole("listitem", { name: "Renamed" })).toBeVisible();
	await expect(page).toHaveURL(onRooms);
	expect(await sent(page)).toEqual(["probe_room", "update_room"]);
});

test("a double click or a double Enter saves once", async ({ page }) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByRole("button", { name: "Save changes" }).dblclick();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	expect(await sent(page)).toEqual(["update_room"]);
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByLabel("Room name").focus();
	await page.keyboard.press("Enter");
	await page.keyboard.press("Enter");
	await expect(page).toHaveURL((u) => u.pathname === "/");
	expect(await sent(page)).toEqual(["update_room", "update_room"]);
});

test("delete asks first, ends on Rooms, and going back says it is gone", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2&mockActive=1");
	await page.getByRole("link", { name: /switch room$/ }).click();
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	const remove = page.getByRole("button", { name: "Delete room" });
	const dialog = page.getByRole("dialog", { name: "Delete Room 1?" });
	await remove.click();
	await dialog.getByRole("button", { name: "Cancel" }).click();
	await expect(dialog).toBeHidden();
	await expect(remove).toBeFocused();
	await remove.click();
	await dialog.getByRole("button", { name: "Delete" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	await expect(page.getByRole("main").getByRole("listitem")).toHaveCount(1);

	await page.keyboard.press("Alt+ArrowLeft");
	await expect(
		page.getByRole("heading", { level: 1, name: "This room no longer exists" }),
	).toBeVisible();
	await expect(page.getByRole("alert")).toHaveCount(0);
	await page.getByRole("link", { name: "Back to rooms" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	expect(errors).toEqual([]);
});

test("delete with no keyring goes to Rooms, and a notification says so", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/room/room-1/edit?mockRooms=1&mockNoKeyring=1");
	await page.getByRole("button", { name: "Delete room" }).click();
	await page
		.getByRole("dialog")
		.getByRole("button", { name: "Delete" })
		.click();
	await expect(
		page.getByRole("heading", { name: "No saved rooms yet" }),
	).toBeVisible();
	await expect(page.locator("[data-scroll-restoration-id=page]")).toBeFocused();
	await expect(left(page, "Room 1")).toContainText("Room deleted, but");
});

test("a password left in the keyring is told of on the page you went to, with another room connected", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "fr");
	await page.goto("/?mockRooms=2&mockNoKeyring=1&mockTicks=0");
	await page.getByRole("button", { name: "Connecter Room 2" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/room/room-2");
	await page.getByRole("link", { name: /changer de salon$/ }).click();
	const settings = page.getByRole("heading", { level: 1, name: "Réglages" });

	await page.getByRole("link", { name: "Modifier Room 1" }).click();
	const cleared = await hold(page, "update_room", true);
	await page
		.getByRole("button", { name: "Supprimer le mot de passe enregistré" })
		.click();
	await page.getByRole("button", { name: "Enregistrer" }).click();
	await expect(
		page.getByRole("button", { name: "Enregistrement…" }),
	).toBeVisible();
	await page.keyboard.press("Control+,");
	await expect(settings).toBeVisible();
	await expect(left(page, "Room 1")).toHaveCount(0);
	await cleared();
	await expect(left(page, "Room 1")).toContainText(
		"Modifications enregistrées, mais l'ancien mot de passe n'a pas pu être retiré du trousseau système.",
	);
	await expect(settings).toBeVisible();
	expect(errors).toEqual([]);
});

test("hundreds of players: a filter, and Save always in view", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockPlayers=300");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	// A saved room has the mock's 12 players: a check brings the others.
	const save = page.getByRole("button", { name: "Save changes" });
	await page.getByLabel("Server", { exact: true }).fill("archipelago.gg:40000");
	await save.click();
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	const summary = page.getByText("Show the 310 other players");
	await summary.click();
	await expect(page.getByRole("checkbox")).toHaveCount(312);
	await expect(save).toBeInViewport({ ratio: 1 });
	const filter = page.getByRole("searchbox", {
		name: "Filter players and games",
	});
	await filter.fill("player_299");
	await expect(page.getByRole("checkbox")).toHaveCount(3);
	await filter.press("Enter");
	await expect(filter).toBeVisible();
	await page.getByRole("checkbox", { name: /^Player_299/ }).check();
	await save.click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
	const calls = await updateCalls(page);
	expect(calls).toHaveLength(2);
	expect(calls[1].input.my_slots).toEqual([
		"Gravi_Emerald",
		"Gravi_Zelda",
		"Player_299",
	]);
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await expect(
		page.getByRole("checkbox", { name: /^Player_299/ }),
	).toBeVisible();
	const overflow = await page
		.locator('[data-scroll-restoration-id="page"]')
		.evaluate((el) => el.scrollWidth - el.clientWidth);
	expect(overflow).toBe(0);
});

test("a room deleted after you went elsewhere doesn't pull you to Rooms", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/room/room-2/edit?mockRooms=2&mockActive=1&mockTicks=0");
	const remove = async () => {
		await page.getByRole("button", { name: "Delete room" }).click();
		await page
			.getByRole("dialog")
			.getByRole("button", { name: "Delete" })
			.click();
	};
	const deleted = await hold(page, "delete_room");
	await remove();
	await page.keyboard.press("Control+,");
	const settings = page.getByRole("heading", { level: 1, name: "Settings" });
	await expect(settings).toBeVisible();
	await deleted();
	// Time for the page that must not open.
	await page.waitForTimeout(200);
	await expect(page).toHaveURL((u) => u.pathname === "/settings");

	// Already on Rooms: the room goes from the list.
	await page.getByRole("link", { name: /switch room$/ }).click();
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	const again = await hold(page, "delete_room", true);
	await remove();
	await page.keyboard.press("Alt+ArrowLeft");
	const room = page.getByRole("listitem", { name: "Room 1" });
	await expect(room).toBeVisible();
	await again();
	await expect(room).toHaveCount(0);
});

test("a save or a delete that ends while you type in the chat leaves you there", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/settings?mockRooms=3&mockActive=1&mockTicks=0&mockNoKeyring=1",
	);
	const chat = page.locator("#chat-input");
	const rooms = page.getByRole("heading", { level: 1, name: "Rooms" });
	await page.getByRole("link", { name: /switch room$/ }).click();
	const saved = await hold(page, "update_room");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByRole("button", { name: "Save changes" }).click();
	await chat.click();
	await page.keyboard.type("half a");
	await saved();
	await expect(rooms).toBeVisible();
	await page.keyboard.type(" message?");
	await expect(chat).toHaveValue("half a message?");

	// Its password stays in the keyring: a pop-up says so, and takes no focus.
	const cleared = await hold(page, "update_room");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await removeButton(page).click();
	await page.getByRole("button", { name: "Save changes" }).click();
	await chat.fill("");
	await cleared();
	await expect(rooms).toBeVisible();
	const popUp = left(page, "Room 1");
	await expect(popUp).toBeVisible();
	await page.keyboard.type("hello?");
	await expect(chat).toHaveValue("hello?");
	// It is over the button that deletes.
	await popUp.getByRole("button").click();

	const deleted = await hold(page, "delete_room");
	// A click is yours: the new page has the focus.
	await page.getByRole("link", { name: "Edit Room 2" }).click();
	const column = page.locator("[data-scroll-restoration-id=page]");
	await expect(column).toBeFocused();
	await page.getByRole("button", { name: "Delete room" }).click();
	await page
		.getByRole("dialog")
		.getByRole("button", { name: "Delete" })
		.click();
	await page.keyboard.press("Escape");
	await chat.fill("");
	await deleted();
	await expect(rooms).toBeVisible();
	await page.keyboard.type("bye?");
	await expect(chat).toHaveValue("bye?");

	// So are the keys, from the chat too.
	await page.keyboard.press("Control+,");
	await expect(column).toBeFocused();
	expect(errors).toEqual([]);
});
