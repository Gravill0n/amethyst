import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const css = readFileSync(new URL("./index.css", import.meta.url), "utf8");
const tokens = Object.fromEntries(
	[...css.matchAll(/--color-([a-z-]+): (#[0-9a-f]{6});/gi)].map((m) => [
		m[1],
		m[2],
	]),
);

const SURFACES = ["deep", "page", "panel", "raised"];
/** Never a text colour; any token not named here or above is one. */
const NOT_TEXT = ["line", "done"];

/** WCAG 2.2 contrast ratio: https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio */
function contrast(a: string, b: string): number {
	const [hi, lo] = [a, b]
		.map((hex) => {
			const [r, g, b] = [1, 3, 5].map((i) => {
				const c = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
				return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
			});
			return 0.2126 * r + 0.7152 * g + 0.0722 * b;
		})
		.sort((x, y) => y - x);
	return (hi + 0.05) / (lo + 0.05);
}

test("Tailwind's own colours are gone", () => {
	expect(css).toContain("--color-*: initial;");
});

test("every text token has at least 4.5:1 on every surface", () => {
	expect(contrast("#ffffff", "#000000")).toBeCloseTo(21);
	expect(Object.keys(tokens)).toEqual(
		expect.arrayContaining([...SURFACES, ...NOT_TEXT, "ink", "dim"]),
	);
	const low = Object.keys(tokens)
		.filter((t) => !SURFACES.includes(t) && !NOT_TEXT.includes(t))
		.flatMap((t) =>
			SURFACES.map((s) => ({
				pair: `${t} on ${s}`,
				ratio: contrast(tokens[t], tokens[s]),
			})),
		)
		.filter((p) => p.ratio < 4.5);
	expect(low).toEqual([]);
});

test("the window starts in the page's colour", () => {
	const conf = JSON.parse(
		readFileSync(
			new URL("../src-tauri/tauri.conf.json", import.meta.url),
			"utf8",
		),
	);
	expect(conf.app.windows[0]).toMatchObject({
		backgroundColor: tokens.page.toUpperCase(),
		theme: "Dark",
	});
});
