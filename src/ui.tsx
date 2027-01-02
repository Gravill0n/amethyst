import { Search } from "lucide-react";
import {
	type FocusEvent,
	type ReactNode,
	type RefObject,
	useLayoutEffect,
	useRef,
} from "react";
import { m } from "./paraglide/messages.js";
import { SHORTCUTS, type ShortcutId, useShortcut } from "./shortcuts.ts";

/** The top of a page: its title (the only h1), a line under it, and its actions on the right. */
export function PageHeader(props: {
	title: string;
	sub?: ReactNode;
	children?: ReactNode;
}) {
	return (
		<div className="flex flex-wrap items-end justify-between gap-3">
			<div className="min-w-0">
				<h1 className="text-[28px] leading-9 wrap-anywhere">{props.title}</h1>
				{props.sub && <p className="mt-0.5 text-dim">{props.sub}</p>}
			</div>
			{props.children}
		</div>
	);
}

/** The keys of a shortcut, or nothing if it has none. */
export function Kbd(props: { id: ShortcutId; inList?: boolean }) {
	const shortcut = SHORTCUTS[props.id];
	const keys = (props.inList && shortcut?.listKeys?.()) || shortcut?.keys;
	return (
		keys && (
			<kbd className="shrink-0 rounded-sm border border-line px-1.5 font-sans text-xs leading-4.5 font-normal whitespace-nowrap text-dim">
				{keys}
			</kbd>
		)
	);
}

/** Closes a dialog, and shows the key that does. */
export const CloseButton = (props: { onClick: () => void }) => (
	<button
		type="button"
		aria-label={`${m.shortcuts_close()} (${m.shortcuts_leave_keys()})`}
		onClick={props.onClick}
		className="-m-2 flex rounded-lg p-2 hover:bg-raised"
	>
		<Kbd id="leave" inList />
	</button>
);

/** Buttons of which one is pressed: what a list shows. */
export function PressedGroup<T extends string>(props: {
	label: string;
	options: [T, ReactNode][];
	value: T;
	onChange: (value: T) => void;
}) {
	return (
		// biome-ignore lint/a11y/useSemanticElements: a fieldset can't be laid out like this.
		<div role="group" aria-label={props.label} className="flex flex-wrap gap-2">
			{props.options.map(([value, text]) => (
				<button
					key={value}
					type="button"
					aria-pressed={value === props.value}
					onClick={() => props.onChange(value)}
					className="min-h-10 rounded-lg border border-line px-3.5 text-dim hover:bg-raised aria-pressed:border-accent aria-pressed:bg-raised aria-pressed:text-ink"
				>
					{text}
				</button>
			))}
		</div>
	);
}

/** The field that filters a page's list; its shortcut goes there. */
export function FilterField(props: {
	label: string;
	value: string;
	onChange: (value: string) => void;
	onBlur?: () => void;
}) {
	const input = useRef<HTMLInputElement>(null);
	useShortcut("filter", () => input.current?.focus());
	return (
		<label className="flex min-h-10 min-w-0 flex-1 basis-64 items-center gap-2.5 rounded-lg border border-line bg-deep px-2.5 text-dim outline-offset-2 outline-accent has-focus-visible:outline-2 tight:basis-full tight:gap-1.5 tight:px-2">
			<Search aria-hidden size={16} className="shrink-0" />
			<input
				ref={input}
				type="search"
				autoComplete="off"
				aria-label={props.label}
				placeholder={props.label}
				className="min-w-0 flex-1 bg-transparent text-ink outline-none"
				value={props.value}
				onChange={(e) => props.onChange(e.target.value)}
				onBlur={props.onBlur}
			/>
			<Kbd id="filter" />
		</label>
	);
}

type Checks = { done: number; inLogic: number | null; total: number };

/** What a game's bar shows, in words. */
export const progressText = ({ done, inLogic, total }: Checks) =>
	inLogic === null
		? m.progress_label_no_logic({ done, total })
		: m.progress_label({ done, in_logic: inLogic, total });

/** The slanted bar of a game's checks: done, then in logic (null when unknown), then the rest. */
export function ProgressBar(props: Checks & { height?: string }) {
	const { done, inLogic, total } = props;
	const width = (n: number) => `${(100 * n) / (total || 1)}%`;
	return (
		<span
			// Without checks it says nothing: a game that never connected has none yet.
			{...(total > 0 && { role: "img", "aria-label": progressText(props) })}
			className={`flex w-full -skew-x-24 gap-0.5 ${props.height ?? "h-1"}`}
		>
			{done > 0 && <span className="bg-done" style={{ width: width(done) }} />}
			{!!inLogic && (
				<span className="bg-ok" style={{ width: width(inLogic) }} />
			)}
			{/* The current or hovered sidebar entry has the track's usual colour. */}
			<span className="flex-1 bg-raised group-hover:bg-line group-aria-[current=page]:bg-line" />
		</span>
	);
}

/** Keeps the focus in `box` when an update removes what had it, or what an open dialog will give it
 * back to: what took its place gets it, or `onEmpty` decides when nothing is left. Give the result to
 * `box`. */
export function useKeptFocus(
	box: RefObject<HTMLElement | null>,
	onEmpty?: () => void,
) {
	const focused = useRef<{ el: Element; at: number } | null>(null);
	const places = () => [
		...(box.current?.querySelectorAll<HTMLElement>(
			"a, button, input, summary",
		) ?? []),
	];
	useLayoutEffect(() => {
		// Without `box` there is another page, which decides itself.
		if (!box.current) focused.current = null;
		const f = focused.current;
		if (!f) return;
		const all = places();
		if (f.el.isConnected) {
			f.at = all.indexOf(f.el as HTMLElement);
			return;
		}
		const lost = () =>
			document.activeElement?.matches("body, dialog, dialog *");
		if (lost()) {
			// None either for what isn't one of them, such as a row.
			const next = all[Math.min(f.at, all.length - 1)];
			if (next) next.focus({ preventScroll: true });
			else onEmpty?.();
		}
		// Somewhere else now: what you gave it to since, on leaving a dialog, or what `onEmpty` did.
		if (!lost() && focused.current === f) focused.current = null;
	});
	return {
		onFocus: (e: FocusEvent) => {
			const el = e.target as HTMLElement;
			focused.current = { el, at: places().indexOf(el) };
		},
		// Not told of what React removes. When the window loses the focus, its element keeps its own.
		onBlur: (e: FocusEvent) => {
			if (
				document.activeElement !== e.target &&
				!document.querySelector("dialog[open]")
			)
				focused.current = null;
		},
	};
}
