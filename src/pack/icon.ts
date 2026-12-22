// PopTracker 0.35.4 item icons: `path[:mods]` (`TrackerView::makeItem`, trackerview.cpp:216-226)
// and the mods as CSS filters (`imageModsToFilters` trackerview.cpp:29-82, `ImageFilter::apply`
// uilib/imagefilter.cpp).

/** One stacked image: the base, then each `overlay|path` above it. */
export type Layer = { path: string; filter: string };

/** `grey`: 0% saturation and 67% brightness. */
const GREY = "grayscale(1) brightness(0.667)";

const num = (s: string | undefined, dflt: number) => {
	const n = Number.parseFloat(s ?? "");
	return Number.isFinite(n) ? Math.min(255, Math.max(0, n)) : dflt;
};

/** One filter as CSS: "" for a no-op, null when unknown. */
function filter(name: string, args: string[]): string | null {
	switch (name) {
		case "grey":
		case "gray":
		case "disable":
			return GREY;
		case "greyscale":
		case "grayscale":
			return "grayscale(1)";
		case "saturation":
			return `saturate(${num(args[0], 0.5)})`;
		case "brightness":
			return `brightness(${num(args[0], 0.5)})`;
		case "dim":
			return "brightness(0.5)";
		// What packs write to turn the default mods off (`disabled_img_mods`); not a filter.
		case "none":
			return "";
		default:
			return null;
	}
}

const isDisabled = (mod: string) => mod === "@disabled" || mod === "@disable";
/** `commasplit`: trimmed, a trailing comma ignored. */
const split = (s: string) => {
	const out = s.split(",").map((x) => x.trim());
	return out.at(-1) === "" ? out.slice(0, -1) : out;
};

const join = (a: string, b: string) => (a && b ? `${a} ${b}` : a || b);

/**
 * `icon` (`path` or `path:mods`, split at the first `:`) as layers bottom first, each with its
 * CSS filter. Mods apply in order to everything drawn so far, so a filter after an overlay also
 * covers the overlay; an overlay's own trailing args are filters for it alone. `unknown` lists
 * the mods without an equivalent (they do nothing, like in PopTracker). `@disabled` (and
 * `@disable`) stands for the pack's `disabled_image_filter` list (`disabled`).
 */
export function parseIcon(
	icon: string,
	disabled = "grey",
): {
	layers: Layer[];
	unknown: string[];
} {
	const i = icon.indexOf(":");
	const layers: Layer[] = [
		{ path: i < 0 ? icon : icon.slice(0, i), filter: "" },
	];
	const unknown: string[] = [];
	const mods = (i < 0 ? [] : split(icon.slice(i + 1))).flatMap((m) =>
		isDisabled(m) ? split(disabled) : [m],
	);
	for (const mod of mods.filter(Boolean)) {
		const [name, ...args] = mod.split("|");
		if (name === "overlay") {
			if (!args.length) continue;
			const own = args
				.slice(1)
				.flatMap((a) => (isDisabled(a) ? split(disabled) : [a]))
				.map((a) => {
					const css = filter(a, []);
					if (css === null) unknown.push(a);
					return css ?? "";
				});
			layers.push({ path: args[0], filter: own.reduce(join, "") });
			continue;
		}
		const css = filter(name, args);
		if (css === null) unknown.push(name);
		else if (css) for (const l of layers) l.filter = join(l.filter, css);
	}
	return { layers, unknown };
}
