import type { ReactNode } from "react";
import { m } from "./paraglide/messages.js";
import { SHORTCUTS, type ShortcutId } from "./shortcuts.ts";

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

/** Buttons of which one is pressed: what a list shows. */
export function PressedGroup<T extends string>(props: {
	label: string;
	options: [T, string][];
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
			role="img"
			aria-label={progressText(props)}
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
