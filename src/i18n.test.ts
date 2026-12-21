import { expect, test } from "vitest";
import en from "../messages/en.json";
import fr from "../messages/fr.json";

test("en and fr define the same message keys", () => {
	expect(Object.keys(fr).sort()).toEqual(Object.keys(en).sort());
});
