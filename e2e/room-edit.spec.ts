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

type Call = {
	cmd: string;
	args: { id: string; input: Record<string, unknown> };
};

async function updateCalls(page: Page) {
	const calls = await page.evaluate(
		() => (window as unknown as { __mockIpcCalls: Call[] }).__mockIpcCalls,
	);
	return calls.filter((c) => c.cmd === "update_room").map((c) => c.args);
}

test("edit from the list: rename and re-tick slots without a check", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=2");

	// Room 2 has no password: no remove checkbox.
	await page.getByRole("link", { name: "Edit Room 2" }).click();
	await expect(
		page.getByRole("heading", { name: "Edit Room 2" }),
	).toBeVisible();
	await expect(page.getByLabel("Remove saved password")).toHaveCount(0);
	await page.getByRole("button", { name: "Cancel" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");

	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/edit$/);
	const password = page.getByLabel("Password (optional)");
	await expect(password).toHaveValue("");
	await expect(password).toHaveAttribute("placeholder", "Unchanged");
	await expect(password).toHaveAttribute("type", "password");
	await expect(page.getByLabel("Remove saved password")).toBeVisible();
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
	expect(errors).toEqual([]);
});

test("edit from the password banner: check server, Clear, then Set with no keyring", async ({
	page,
}) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockActive=1&mockBanner=PasswordRejected");
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(page).toHaveURL(/\/room\/room-1\/edit$/);

	const save = page.getByRole("button", { name: "Save changes" });
	const check = page.getByRole("button", { name: "Check server" });
	const server = page.getByLabel("Server", { exact: true });
	await page.getByRole("checkbox", { name: /Gravi_Zelda/ }).uncheck();
	await page.getByRole("checkbox", { name: /^Ash/ }).check();
	await server.fill("archipelago.gg:40000");
	await expect(save).toBeDisabled();
	await expect(save).toHaveAccessibleDescription(
		"The server or password changed: check the server before saving.",
	);
	// Back to the saved server: no check needed.
	await server.fill("archipelago.gg:38280");
	await expect(save).toBeEnabled();
	await server.fill("archipelago.gg:40000");
	await check.click();
	await expect(
		page.getByText("Server checked: 12 player slots."),
	).toBeVisible();
	await expect(page.getByRole("checkbox", { name: /^Ash/ })).toBeChecked();
	await save.click();

	await expect(page).toHaveURL(/\/room\/room-1$/);
	const rowheaders = page.getByRole("rowheader");
	await expect(rowheaders.nth(0)).toContainText("Ash");
	await expect(rowheaders.nth(1)).toContainText("Gravi_Emerald");
	await expect(rowheaders.nth(2)).not.toContainText("Gravi_Zelda");

	// Remove the saved password.
	await page.getByRole("link", { name: "Edit room" }).click();
	const remove = page.getByLabel("Remove saved password");
	const password = page.getByLabel("Password (optional)");
	await password.fill("x");
	await expect(remove).toBeDisabled();
	await password.fill("");
	await remove.check();
	await expect(password).toBeDisabled();
	await save.click();
	await expect(page).toHaveURL(/\/room\/room-1$/);

	// A new password with no keyring: nothing is saved.
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(remove).toHaveCount(0);
	await password.fill("nokeyring");
	await expect(save).toBeDisabled();
	await check.click();
	await expect(save).toBeEnabled();
	await save.click();
	await expect(page.getByRole("alert")).toContainText(
		"No system keyring available",
	);
	await expect(page).toHaveURL(/\/room\/room-1\/edit/);
	await page.getByRole("button", { name: "Cancel" }).click();
	await page.getByRole("link", { name: "Edit room" }).click();
	await expect(page.getByLabel("Remove saved password")).toHaveCount(0);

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

test("a check that finds another seed blocks Save", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto("/room/room-1/edit?mockRooms=1&mockKnownSlot=othseed");
	const save = page.getByRole("button", { name: "Save changes" });
	await expect(save).toBeEnabled();
	await page.getByRole("button", { name: "Check server" }).click();
	await expect(page.getByRole("alert")).toHaveText(
		"This server hosts a different seed: add it as a new room.",
	);
	await expect(save).toBeDisabled();
	expect(await updateCalls(page)).toEqual([]);
	expect(errors).toEqual([]);
});

test("clearing a password with no keyring warns after saving", async ({
	page,
}) => {
	await useLocale(page, "en");
	await page.goto("/?mockRooms=1&mockNoKeyring=1");
	await page.getByRole("link", { name: "Edit Room 1" }).click();
	await page.getByLabel("Remove saved password").check();
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(page.getByRole("alert")).toHaveText(
		"Changes saved, but the old password could not be removed from the system keyring.",
	);
	await page.getByRole("button", { name: "Continue" }).click();
	await expect(page).toHaveURL((u) => u.pathname === "/");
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
	await expect(
		page.getByLabel("Supprimer le mot de passe enregistré"),
	).toBeVisible();
	await page.getByLabel("Mot de passe (facultatif)").fill("secret");
	await expect(
		page.getByText(
			"Le serveur ou le mot de passe a changé : vérifiez le serveur avant d'enregistrer.",
		),
	).toBeVisible();
	await page.getByRole("button", { name: "Vérifier le serveur" }).click();
	await expect(
		page.getByText("Serveur vérifié : 12 emplacements joueurs."),
	).toBeVisible();
	await expect(page.locator("main")).not.toContainText(
		/\b(Edit|Check server|Unchanged|Remove saved password|Save changes|Cancel)\b/,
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
	await page.getByRole("button", { name: "Check server" }).click();
	await page.getByRole("button", { name: "Save changes" }).click();
	await expect(page).toHaveURL(/\/$/);
	const [call] = await updateCalls(page);
	expect(call.input).toMatchObject({
		server: "archipelago.gg:38282",
		web_tracker: { room_id: "MOCKROOM", tracker_id: "MOCKTRACKER" },
	});
	expect(errors).toEqual([]);
});

test("refresh the port from the room page, check, save", async ({ page }) => {
	const errors = trackErrors(page);
	await useLocale(page, "en");
	await page.goto(
		"/?mockRooms=1&mockActive=1&mockWebTracker=1&mockBanner=PasswordRejected",
	);
	await page.getByRole("link", { name: "Edit room" }).click();
	const server = page.getByLabel("Server", { exact: true });
	const save = page.getByRole("button", { name: "Save changes" });
	await expect(server).toHaveValue("archipelago.gg:38280");
	await page
		.getByRole("button", { name: "Refresh port from room page" })
		.click();
	await expect(server).toHaveValue("archipelago.gg:38282");
	await expect(page.getByText("Filled from the room page.")).toBeVisible();
	await expect(save).toBeDisabled();
	await page.getByRole("button", { name: "Check server" }).click();
	await expect(save).toBeEnabled();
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
		name: "Refresh port from room page",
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
		name: "Mettre à jour le port depuis la page du salon",
	});
	await fr.click();
	await expect(fr).toHaveAccessibleDescription(
		"La page du salon n'indique pas encore de port : lancez le salon, puis réessayez.",
	);
	expect(errors).toEqual([]);
});
