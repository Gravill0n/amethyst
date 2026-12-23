import { expect, test, vi } from "vitest";
import { getPackState, getPackUi, type PackState } from "../ipc.ts";
import { MOCK_PACK_UI, mockPackState, seedPack } from "../mock/pack.ts";
import { pullPack } from "./PackView.tsx";

vi.mock("../ipc.ts", async (orig) => ({
	...(await orig<typeof import("../ipc.ts")>()),
	getPackState: vi.fn(),
	getPackUi: vi.fn(),
}));

const stateAt = (rev: number): PackState => ({
	...mockPackState(seedPack()),
	rev,
	ui_rev: MOCK_PACK_UI.rev,
});

test("overlapping pulls resolved in reverse order keep the newest state", async () => {
	vi.mocked(getPackUi).mockResolvedValue(MOCK_PACK_UI);
	const replies: ((st: PackState) => void)[] = [];
	vi.mocked(getPackState).mockImplementation(
		() => new Promise((resolve) => replies.push(resolve)),
	);
	const refs = { rev: { current: null }, uiRev: { current: null } };
	const shown: number[] = [];
	const set = { state: (st: PackState) => shown.push(st.rev), ui: () => {} };
	const pull = () => pullPack("Gravi_Emerald", refs, () => true, set);

	const first = pull();
	replies[0](stateAt(5));
	await first;
	const older = pull();
	const newer = pull();
	replies[2](stateAt(7));
	await newer;
	replies[1](stateAt(6));
	await older;

	expect(shown).toEqual([5, 7]);
	expect(refs.rev.current).toBe(7);
	expect(getPackUi).toHaveBeenCalledTimes(1);
});
