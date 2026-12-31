import { m } from "./paraglide/messages.js";

/** The slanted bar of a game's checks: done, then in logic (null when unknown), then the rest. */
export function ProgressBar(props: {
	done: number;
	inLogic: number | null;
	total: number;
}) {
	const { done, inLogic, total } = props;
	const width = (n: number) => `${(100 * n) / (total || 1)}%`;
	return (
		<span
			role="img"
			aria-label={
				inLogic === null
					? m.progress_label_no_logic({ done, total })
					: m.progress_label({ done, in_logic: inLogic, total })
			}
			className="flex h-1 w-full -skew-x-24 gap-0.5"
		>
			{done > 0 && <span className="bg-done" style={{ width: width(done) }} />}
			{!!inLogic && (
				<span className="bg-ok" style={{ width: width(inLogic) }} />
			)}
			{/* The current sidebar entry has the track's usual colour. */}
			<span className="flex-1 bg-raised group-aria-[current=page]:bg-line" />
		</span>
	);
}
