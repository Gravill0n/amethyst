import type { Page } from "@playwright/test";

type Invoke = (cmd: string, ...rest: unknown[]) => Promise<unknown>;

/** From now on, keeps the answers to `cmd` back until the returned function is called. */
export async function hold(page: Page, cmd: string) {
	// `goto` can come back before the app has set its mock up.
	await page.waitForFunction(() => "__TAURI_INTERNALS__" in window);
	await page.evaluate((held) => {
		const w = window as unknown as {
			__TAURI_INTERNALS__: { invoke: Invoke };
			__release: () => void;
		};
		const { invoke } = w.__TAURI_INTERNALS__;
		const released = new Promise<void>((r) => {
			w.__release = r;
		});
		w.__TAURI_INTERNALS__.invoke = async (c, ...rest) => {
			const answer = invoke(c, ...rest);
			if (c === held) {
				await answer.catch(() => {});
				await released;
			}
			return answer;
		};
	}, cmd);
	return () =>
		page.evaluate(() =>
			(window as unknown as { __release: () => void }).__release(),
		);
}
