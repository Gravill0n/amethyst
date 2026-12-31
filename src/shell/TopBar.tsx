import { useRouter } from "@tanstack/react-router";
import { ArrowLeft, ArrowRight, Search } from "lucide-react";
import { useEffect, useState } from "react";
import { m } from "../paraglide/messages.js";
import { SHORTCUTS, useShortcut } from "../shortcuts.ts";
import { Kbd } from "../ui.tsx";

/** Back and forward, by button and by key, then the box that opens "Go to anything". */
export function TopBar({ onJump }: { onJump: () => void }) {
	const { history } = useRouter();
	// The browser doesn't say whether there is a page to go forward to. The router numbers its
	// entries: a new page is the last one, and any other move keeps the last one.
	// ponytail: Forward is unavailable after a reload (language change) until you go back once.
	const [{ at, last }, setPlace] = useState(() => {
		const at = history.location.state.__TSR_index;
		return { at, last: at };
	});
	useEffect(
		() =>
			history.subscribe(({ location, action }) => {
				const at = location.state.__TSR_index;
				setPlace((p) => ({
					at,
					last: action.type === "PUSH" ? at : Math.max(p.last, at),
				}));
			}),
		[history],
	);
	const back = () => at > 0 && history.back();
	const forward = () => at < last && history.forward();
	useShortcut("back", back);
	useShortcut("forward", forward);

	return (
		<header className="flex px-4 pt-4">
			{(
				[
					[m.nav_back(), SHORTCUTS.back?.keys, ArrowLeft, back, at > 0],
					[
						m.nav_forward(),
						SHORTCUTS.forward?.keys,
						ArrowRight,
						forward,
						at < last,
					],
				] as const
			).map(([name, keys, Icon, go, can]) => (
				<button
					key={keys}
					type="button"
					aria-label={name}
					title={`${name} (${keys})`}
					// Not `disabled`, which would lose the focus on the first and last page.
					aria-disabled={!can}
					onClick={go}
					className="grid h-11 w-10 place-items-center rounded-lg not-aria-disabled:hover:bg-raised aria-disabled:opacity-40"
				>
					<Icon aria-hidden size={20} />
				</button>
			))}
			<button
				type="button"
				aria-haspopup="dialog"
				onClick={onJump}
				className="ml-3 flex h-11 min-w-0 flex-[0_1_460px] items-center gap-2.5 rounded-lg border border-line px-3 text-left text-dim hover:bg-raised"
			>
				<Search aria-hidden size={18} className="shrink-0" />
				<span className="min-w-0 flex-1 truncate">{m.jump_search()}</span>{" "}
				<Kbd id="jump" />
			</button>
		</header>
	);
}
