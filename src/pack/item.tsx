// A PopTracker 0.35.4 item widget (ui/item.cpp `Item::render`) showing `TrackerView::updateItem`'s
// state (trackerview.cpp:597-670, applied in packui.rs), with its mouse mapping (:234-247).
import type { CSSProperties, KeyboardEvent, MouseEvent } from "react";
import type { ItemButton, ItemUi } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { parseIcon } from "./icon.ts";
import { warnOnce } from "./layout.tsx";
import { type Align, color } from "./style.ts";

export type ItemProps = {
	code: string;
	/** Undefined for a code the pack doesn't know: a blank placeholder, like PopTracker's. */
	item: ItemUi | undefined;
	/** A pack image path as a URL. */
	img: (path: string) => string;
	smooth: boolean;
	/** The pack's `disabled_image_filter`. */
	disabled: string;
	click: (code: string, button: ItemButton) => void;
	/** In px; -1 or less: the image's own size. */
	width: number;
	height: number;
	/** `item_h_alignment`, `item_v_alignment` of the image in its box. */
	align: [Align, Align];
	style?: CSSProperties;
};

const H = { start: "left", center: "center", end: "right" } as const;
const V = { start: "top", center: "center", end: "bottom" } as const;
/** `FontStore::sizeFromData(DEFAULT_FONT_SIZE, …)`: 0 or less is that much off 11. */
const OVERLAY_POS = {
	left: { left: 0 },
	right: { right: 0 },
	center: { left: "50%", transform: "translateX(-50%)" },
} as const;
const fontSize = (n: number) => (n <= 0 ? 11 + n : n);

export function Item({
	code,
	item,
	img,
	smooth,
	disabled,
	click,
	width,
	height,
	align,
	style,
}: ItemProps) {
	const box: CSSProperties = {
		...style,
		...(width > 0 && { width }),
		...(height > 0 && { height }),
	};
	if (!item)
		return (
			<span
				aria-hidden
				className="relative block shrink-0"
				style={box}
				data-item={code}
			/>
		);

	const { layers, unknown } = parseIcon(item.icon, disabled);
	for (const mod of unknown)
		warnOnce(`mod:${mod}`, `Unsupported image mod "${mod}", ignored`);
	const fit: CSSProperties = {
		objectFit: "contain",
		objectPosition: `${H[align[0]]} ${V[align[1]]}`,
		imageRendering: smooth ? "auto" : "pixelated",
	};
	const label = item.overlay ? `${item.name} ${item.overlay}` : item.name;

	// Right: Secondary without the context menu; middle: Toggle; back/forward: Prev/Next. Back
	// and forward are taken on mouseup, where cancelling also stops the history navigation.
	const onAux = (e: MouseEvent) => {
		if (e.button === 1) click(code, "Middle");
	};
	const onUp = (e: MouseEvent) => {
		const b = e.button === 3 ? "Back" : e.button === 4 ? "Forward" : null;
		if (!b) return;
		e.preventDefault();
		click(code, b);
	};
	const onKey = (e: KeyboardEvent) => {
		if (e.key !== "Enter" || !e.shiftKey) return;
		e.preventDefault();
		click(code, "Right");
	};
	return (
		<button
			type="button"
			aria-label={
				item.overridden ? m.pack_item_overridden({ item: label }) : label
			}
			title={item.name}
			data-item={code}
			className="relative block shrink-0 p-0 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-sky-400"
			style={box}
			onClick={() => click(code, "Left")}
			onContextMenu={(e) => {
				e.preventDefault();
				click(code, "Right");
			}}
			onMouseDown={(e) => {
				// No autoscroll on middle press.
				if (e.button === 1) e.preventDefault();
			}}
			onAuxClick={onAux}
			onMouseUp={onUp}
			onKeyDown={onKey}
		>
			{layers.map(
				(l, i) =>
					l.path && (
						<img
							// biome-ignore lint/suspicious/noArrayIndexKey: layers never reorder
							key={i}
							src={img(l.path)}
							alt=""
							draggable={false}
							className={`${i ? "absolute inset-0" : "block"} max-w-none`}
							style={{
								...fit,
								...(width > 0 && { width: "100%" }),
								...(height > 0 && { height: "100%" }),
								...(i > 0 && { width: "100%", height: "100%" }),
								filter: l.filter || undefined,
							}}
						/>
					),
			)}
			{item.overlay && (
				<span
					aria-hidden
					className="absolute bottom-px leading-none font-bold whitespace-nowrap"
					style={{
						...OVERLAY_POS[item.overlay_align],
						fontSize: fontSize(item.overlay_font_size),
						color: color(item.overlay_color) ?? undefined,
						backgroundColor: color(item.overlay_bg) ?? undefined,
						textShadow: "1px 1px 0 #000",
					}}
				>
					{item.overlay}
				</span>
			)}
			{item.overridden && (
				<span
					aria-hidden
					data-overridden
					className="absolute top-0 right-0 size-1.5 rounded-full bg-sky-400 ring-1 ring-black"
				/>
			)}
		</button>
	);
}
