// A PopTracker 0.35.4 location tooltip (ui/maptooltip.cpp `MapTooltip`, :95-280): the location's
// visible sections, each with its name in its rule's colour, one compact chest and its hosted items.
import { Package, PackageOpen, X } from "lucide-react";
import {
	type KeyboardEvent,
	useId,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import type { ItemButton, PackState, PackUi } from "../ipc.ts";
import { m } from "../paraglide/messages.js";
import { HIGHLIGHT_COLORS, sectionColor } from "./colors.ts";
import { Item } from "./item.tsx";
import { color } from "./style.ts";

export type SectionButton = "Left" | "Right";

/** `item_size` default (maptooltip.cpp:132-135). */
const SIZE = 32;
/** Screen px between the popover and the pin or the viewport edge. */
const GAP = 8;

export type LocationPopoverProps = {
	/** Location ID. */
	id: string;
	ui: PackUi;
	state: PackState;
	img: (path: string) => string;
	click: (code: string, button: ItemButton) => void;
	section: (location: string, index: number, button: SectionButton) => void;
	/** The pin's box on screen, read again on every render, scroll and resize. */
	anchor: () => DOMRect | undefined;
	/** After Escape, an outside click or the close button. */
	onClose: () => void;
};

export function LocationPopover({
	id,
	ui,
	state,
	img,
	click,
	section,
	anchor,
	onClose,
}: LocationPopoverProps) {
	const ref = useRef<HTMLDivElement>(null);
	const title = useId();
	const help = useId();
	const loc = ui.locations[id];
	// Chest images that failed to load: the default chest instead (maptooltip.cpp:215-226).
	const [broken, setBroken] = useState<ReadonlySet<string>>(new Set());

	// Shown (light dismiss: Escape and outside clicks close it) with focus inside.
	useLayoutEffect(() => {
		const el = ref.current;
		if (!el || el.matches(":popover-open")) return;
		el.showPopover();
		(
			el.querySelector<HTMLElement>("[data-section] button") ??
			el.querySelector("button")
		)?.focus();
	}, []);
	// Beside the pin, kept inside the viewport.
	useLayoutEffect(() => {
		const el = ref.current;
		if (!el) return;
		const place = () => {
			const a = anchor();
			if (!a) return;
			const { width: w, height: h } = el.getBoundingClientRect();
			const right = a.right + GAP;
			const x =
				right + w + GAP <= innerWidth ? right : Math.max(GAP, a.left - GAP - w);
			const y = Math.max(GAP, Math.min(a.top, innerHeight - h - GAP));
			el.style.left = `${x}px`;
			el.style.top = `${y}px`;
		};
		place();
		addEventListener("scroll", place, true);
		addEventListener("resize", place);
		return () => {
			removeEventListener("scroll", place, true);
			removeEventListener("resize", place);
		};
	});

	if (!loc) return null;
	const sections = loc.sections.flatMap((sec, i) => {
		const [available, , visible, highlight, reach] = state.sections[
			sec.real
		] ?? [0, 0, false, 0, 0];
		// Missing hosted codes are skipped, like PopTracker.
		const hosted = sec.hosted.filter((code) => state.items[code]);
		if (!visible || (sec.count <= 0 && !hosted.length)) return [];
		return [{ sec, i, available, reach, highlight, hosted }];
	});
	const chestKey = (i: number) => (e: KeyboardEvent) => {
		if (e.key !== "Enter" || !e.shiftKey) return;
		e.preventDefault();
		section(id, i, "Right");
	};
	return (
		<div
			ref={ref}
			popover="auto"
			role="dialog"
			aria-labelledby={title}
			data-popover={id}
			// Sync, unlike `toggle`: an Enter on the pin right after Escape opens it again.
			onBeforeToggle={(e) => e.newState === "closed" && onClose()}
			className="m-0 inset-auto max-h-[calc(100vh-16px)] space-y-1 overflow-auto border-0 bg-black/75 p-2 text-sm text-white"
		>
			<div className="flex items-center gap-2">
				<h2 id={title} className="grow font-bold">
					{loc.name}
				</h2>
				<button
					type="button"
					aria-label={m.pack_popover_close()}
					onClick={() => ref.current?.hidePopover()}
					className="rounded p-0.5 hover:bg-white/20 focus-visible:outline-2 focus-visible:outline-sky-400"
				>
					<X aria-hidden size={14} />
				</button>
			</div>
			<p id={help} className="sr-only">
				{m.pack_chest_help()}
			</p>
			{sections.map(({ sec, i, available, reach, highlight, hosted }) => {
				const opened = available <= 0;
				const want = opened ? sec.opened_img : sec.img;
				const path = want && !broken.has(want) ? want : null;
				const Icon = opened ? PackageOpen : Package;
				const glow = HIGHLIGHT_COLORS[highlight];
				return (
					<div key={i} data-section={sec.name}>
						{sec.name && (
							<p className="text-xs" style={{ color: sectionColor(reach) }}>
								{sec.name}
							</p>
						)}
						<div
							className="flex gap-1"
							style={{
								// The highlight colour at a quarter of its alpha.
								backgroundColor: glow
									? `color-mix(in srgb, ${glow} 25%, transparent)`
									: undefined,
							}}
						>
							{sec.count > 0 && (
								<button
									type="button"
									aria-label={m.pack_chest({
										section: sec.name || loc.name,
										left: Math.max(0, available),
										total: sec.count,
									})}
									aria-describedby={help}
									className="relative shrink-0 p-0 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-sky-400"
									style={{ width: SIZE, height: SIZE }}
									onClick={() => section(id, i, "Left")}
									onContextMenu={(e) => {
										e.preventDefault();
										section(id, i, "Right");
									}}
									onKeyDown={chestKey(i)}
								>
									{path ? (
										<img
											src={img(path)}
											onError={() => setBroken((b) => new Set(b).add(path))}
											alt=""
											draggable={false}
											className="size-full object-contain"
											style={{
												imageRendering: ui.smooth.items ? "auto" : "pixelated",
											}}
										/>
									) : (
										<Icon aria-hidden size={SIZE} strokeWidth={1.5} />
									)}
									{/* Compact: the chests left, unless there is only one (maptooltip.cpp:199-206). */}
									{sec.count !== 1 && available > 0 && (
										<span
											aria-hidden
											className="absolute right-0 bottom-px text-[11px] leading-none font-bold"
											style={{
												backgroundColor: color(sec.overlay_bg) ?? undefined,
												textShadow: "1px 1px 0 #000",
											}}
										>
											{available}
										</span>
									)}
								</button>
							)}
							{hosted.map((code) => (
								<Item
									key={code}
									code={code}
									item={state.items[code]}
									img={img}
									smooth={ui.smooth.items}
									disabled={ui.disabled_filter}
									click={click}
									width={SIZE}
									height={SIZE}
									align={["center", "center"]}
								/>
							))}
						</div>
					</div>
				);
			})}
		</div>
	);
}
