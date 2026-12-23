// PopTracker 0.35.4 layout property parsing (core/layoutclass.cpp, core/jsonutil.h,
// uilib/widget.h `Color`), so raw pack layouts style the same way.

/** left, top, right, bottom in px. */
export type Spacing = [number, number, number, number];

/** C `strtol(s, &end, 0)`: decimal, `0x` hex or `0` octal; `[value, rest]`, 0 when no digits. */
function strtol(s: string): [number, string] {
	const m = /^\s*([+-]?)(0x[0-9a-f]+|0[0-7]*|[1-9]\d*)?/i.exec(s);
	const digits = m?.[2];
	if (!m || !digits) return [0, s];
	const n = digits.startsWith("0x")
		? Number.parseInt(digits, 16)
		: digits.length > 1 && digits[0] === "0"
			? Number.parseInt(digits, 8)
			: Number(digits);
	return [m[1] === "-" ? -n : n, s.slice(m[0].length)];
}

/** `to_int`: an integer, or a string that is a whole base-10 integer; anything else is `dflt`. */
export function int(v: unknown, dflt: number): number {
	if (typeof v === "number") return Number.isInteger(v) ? v : dflt;
	if (typeof v === "string" && /^\s*[+-]?\d+$/.test(v)) return Number(v);
	return dflt;
}

/** `LayoutClass::to_spacing`: a number, or `"l[,t[,r[,b]]]"` where r defaults to l and t, b to t. */
export function spacing(v: unknown, dflt: Spacing): Spacing {
	if (typeof v === "number") return [v, v, v, v].map(Math.trunc) as Spacing;
	if (typeof v !== "string" || !v) return dflt;
	// Each field stops at a ',' ("1.5" skips its fraction to the next ',').
	const next = (rest: string): [number, string] | null => {
		if (rest[0] === ".") {
			const i = rest.indexOf(",");
			rest = i < 0 ? "" : rest.slice(i);
		}
		return rest ? strtol(rest.slice(1)) : null;
	};
	const [l, r1] = strtol(v);
	const t = next(r1);
	const r = t && next(t[1]);
	const b = r && next(r[1]);
	const top = t ? t[0] : l;
	return [l, top, r ? r[0] : l, b ? b[0] : top];
}

/** The margin `TrackerView::addLayoutNode` gives a node of `type` inside a `parent`, or null
 * for types it sets none on. Items default to 0, arrays inside an array or a group (both
 * boxes) to 0, everything else to 5. */
export function margin(
	type: string,
	parent: string,
	raw: unknown,
): Spacing | null {
	const five: Spacing = [5, 5, 5, 5];
	const zero: Spacing = [0, 0, 0, 0];
	if (type === "item") return spacing(raw, zero);
	if (type === "array")
		return spacing(raw, parent === "array" || parent === "group" ? zero : five);
	if (type === "canvas" || type === "itemgrid") return spacing(raw, five);
	return null;
}

const hex = (s: string) => Number.parseInt(s, 16) || 0;

/** `Widget::Color`: `#RGB`, `#ARGB`, `#RRGGBB` or `#AARRGGBB` (the `#` optional) as CSS;
 * any other length is transparent. Empty or not a string: null (no background). */
export function color(v: unknown): string | null {
	if (typeof v !== "string" || !v) return null;
	let s = v[0] === "#" ? v.slice(1) : v;
	if (s.length === 3 || s.length === 4) s = [...s].map((c) => c + c).join("");
	if (s.length === 6) s = `ff${s}`;
	if (s.length !== 8) return "rgba(0, 0, 0, 0)";
	const [a, r, g, b] = [0, 2, 4, 6].map((i) => hex(s.slice(i, i + 2)));
	return `rgba(${r}, ${g}, ${b}, ${Math.round((a / 255) * 1000) / 1000})`;
}

export type Align = "start" | "center" | "end";

/** `str2itemHalign`: left, center or right; anything else is `dflt`. */
export function hAlign(v: unknown, dflt: Align = "start"): Align {
	return v === "left"
		? "start"
		: v === "center"
			? "center"
			: v === "right"
				? "end"
				: dflt;
}

/** `str2itemValign`: top, center (or middle) or bottom; anything else is `dflt`. */
export function vAlign(v: unknown, dflt: Align = "start"): Align {
	return v === "top"
		? "start"
		: v === "center" || v === "middle"
			? "center"
			: v === "bottom"
				? "end"
				: dflt;
}

/** `max_width` / `max_height` as CSS, when positive. */
export function maxSize(node: Record<string, unknown>): {
	maxWidth?: number;
	maxHeight?: number;
} {
	const w = int(node.max_width, -1);
	const h = int(node.max_height, -1);
	return {
		...(w > 0 && { maxWidth: w }),
		...(h > 0 && { maxHeight: h }),
	};
}

/** `LayoutClass::to_size`: a number, or `"x[,y]"` where y defaults to x. */
export function size(v: unknown, dflt: [number, number]): [number, number] {
	if (typeof v === "number") return [Math.trunc(v), Math.trunc(v)];
	if (typeof v !== "string" || !v) return dflt;
	const [x, r] = strtol(v);
	let rest = r;
	if (rest[0] === ".") {
		const i = rest.indexOf(",");
		rest = i < 0 ? "" : rest.slice(i);
	}
	return [x, rest ? strtol(rest.slice(1))[0] : x];
}

/** `to_pixel`: 0-7 pick an icon size (3 is 32, 4 is 48), negative and larger values stay. */
const pixel = (n: number) =>
	n >= 0 && n < 8 ? [8, 16, 24, 32, 48, 64, 96, 128][n] : n;

/** A node's `item_size` (through `to_pixel`), then `item_width` / `item_height`; -1 is unset. */
export function itemSize(node: Record<string, unknown>): [number, number] {
	const [x, y] = size(node.item_size, [-1, -1]).map(pixel);
	return [int(node.item_width, x), int(node.item_height, y)];
}
