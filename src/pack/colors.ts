// PopTracker 0.35.4 pin colours (ui/mapwidget.cpp). All opaque except the glows.

/** `_DEFAULT_STATE_COLORS` (mapwidget.cpp:14-52), by pin state bits; the last one is "error". */
export const STATE_COLORS = [
	"#3f3f3f", // done
	"#20ff20", // available
	"#cf1010", // unavailable
	"#ff9f20", // available + unavailable
	"#ffff20", // glitches required
	"#afff20", // available + glitches
	"#ef5500", // unavailable + glitches
	"#ff9f20", // all three
	"#3040ff", // checkable
	"#20ffff", // checkable + available
	"#c010ff", // checkable + unavailable
	"#ff9f20", // checkable + available/unavailable
	"#20d0d0", // checkable + glitches
	"#ff9f20", // checkable + available + glitches
	"#20d0d0", // checkable + unavailable + glitches
	"#ff9f20", // all four
	"#000000", // error
];

/** `DEFAULT_HIGHLIGHT_COLORS` (mapwidget.cpp:54-60) by `Highlight` value; NONE (0) has no glow. */
export const HIGHLIGHT_COLORS: Record<number, string> = {
	[-1]: "rgba(255, 0, 0, 0.8)", // AVOID
	1: "rgba(106, 127, 248, 0.8)", // NO_PRIORITY
	2: "rgba(255, 255, 255, 0.733)", // UNSPECIFIED
	3: "rgba(255, 215, 0, 0.8)", // PRIORITY
};

/** `triangleValues` (mapwidget.cpp:64-81): state bits to colours, in order top, left, bottom, right. */
export const TRIANGLE_VALUES = [
	[0, 0, 0, 0],
	[1, 1, 1, 1],
	[2, 2, 2, 2],
	[2, 2, 1, 1],
	[4, 4, 4, 4],
	[4, 4, 1, 1],
	[2, 2, 4, 4],
	[4, 2, 1, 1],
	[8, 8, 8, 8],
	[8, 8, 1, 1],
	[2, 2, 8, 8],
	[8, 2, 1, 1],
	[4, 4, 8, 8],
	[4, 8, 1, 1],
	[4, 2, 8, 8],
	[4, 2, 1, 8],
];

/** A visible pin's top, left, bottom, right colours: split by `triangleValues` (`SplitRects` is on
 * by default), uniform error colour when out of range (mapwidget.cpp:358-376). */
export function pinColors(state: number): string[] {
	const row = TRIANGLE_VALUES[state];
	return row
		? row.map((v) => STATE_COLORS[v])
		: Array(4).fill(STATE_COLORS[STATE_COLORS.length - 1]);
}

/** `MapTooltip::getSectionColor` (maptooltip.cpp:14-42): `StateColors` mixed 18/255 towards white,
 * by `Tracker::isReachable`'s rule level (`PackState` `reach`), cleared or not (`cleared = false`). */
export function sectionColor(level: number): string {
	if (level === 0) return "#d22020"; // NONE: red
	if (level === 5) return "#ffff2f"; // SEQUENCE_BREAK: yellow
	if (level === 3) return "#3e4dff"; // INSPECT: blue
	return "#ffffff";
}
