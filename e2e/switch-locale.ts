import type { Page } from "@playwright/test";

/** What the language switch in Settings does (locale.spec.ts), without leaving the page. */
export async function switchLocale(page: Page, locale: "en" | "fr") {
	await page.evaluate(
		(l) => localStorage.setItem("PARAGLIDE_LOCALE", l),
		locale,
	);
	await page.reload();
}
