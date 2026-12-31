import type { Page } from "@playwright/test";

type Invoke = (cmd: string, ...rest: unknown[]) => Promise<unknown>;

/** From now on, keeps the answers to `cmd` back until the returned function is called. `early`: the
 * command itself waits too. */
export async function hold(page: Page, cmd: string, early = false) {
	// `goto` can come back before the app has set its mock up.
	await page.waitForFunction(() => "__TAURI_INTERNALS__" in window);
	await page.evaluate(
		([held, early]) => {
			const w = window as unknown as {
				__TAURI_INTERNALS__: { invoke: Invoke };
				__release: () => void;
			};
			const { invoke } = w.__TAURI_INTERNALS__;
			const released = new Promise<void>((r) => {
				w.__release = r;
			});
			w.__TAURI_INTERNALS__.invoke = async (c, ...rest) => {
				if (c === held && early) await released;
				const answer = invoke(c, ...rest);
				if (c === held) {
					await answer.catch(() => {});
					await released;
				}
				return answer;
			};
		},
		[cmd, early] as const,
	);
	return () =>
		page.evaluate(() =>
			(window as unknown as { __release: () => void }).__release(),
		);
}

/** From now on, the commands that `cmd` matches fail with `error`, until the returned function is
 * called. */
export async function fail(page: Page, cmd: RegExp, error = "no") {
	await page.waitForFunction(() => "__TAURI_INTERNALS__" in window);
	const restore = await page.evaluateHandle(
		([cmd, error]) => {
			const tauri = (
				window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }
			).__TAURI_INTERNALS__;
			const { invoke } = tauri;
			tauri.invoke = async (c, ...rest) => {
				if (new RegExp(cmd).test(c)) throw error;
				return invoke(c, ...rest);
			};
			return () => {
				tauri.invoke = invoke;
			};
		},
		[cmd.source, error] as const,
	);
	return () => restore.evaluate((f) => f());
}
