import { useRouter } from "@tanstack/react-router";
import { ArrowLeft, ArrowRight } from "lucide-react";
import { useEffect, useState } from "react";
import { m } from "../paraglide/messages.js";
import { SHORTCUTS, useShortcut } from "../shortcuts.ts";

/** Back and forward, by button and by key. */
export function TopBar() {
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
		</header>
	);
}
