import { useRouter } from "@tanstack/react-router";

/** For a command that ends on another page. Call the result when the command starts; what that gives
 * says whether you went to another page since: the one it started from then no longer decides
 * where you are. */
export function useLeft() {
	const router = useRouter();
	return () => {
		const entry = router.latestLocation.state.__TSR_key;
		return () => router.latestLocation.state.__TSR_key !== entry;
	};
}

/** The page change on its way comes from a command that ended, not from a key or a click. */
let ended = false;

/** Changes page with `change` at the end of a command. */
export function leaveAfter(change: () => unknown) {
	ended = true;
	return change();
}

/** Gives `el` the focus at the end of a command, unless it is in the chat by then: the rest of what
 * you type there would go to the page. */
export function focusAfter(el: HTMLElement | null) {
	if (document.activeElement?.id !== "chat-input")
		el?.focus({ preventScroll: true });
}

/** For every navigation: when it opens another page, gives its column the focus. */
export function focusPage(column: HTMLElement | null, opens: boolean) {
	const after = ended;
	ended = false;
	if (!opens) return;
	if (after) focusAfter(column);
	else column?.focus();
}
