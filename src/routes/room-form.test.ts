import { expect, test } from "vitest";
import { serverIssue } from "./room-form.tsx";

test("server accepts host:port and ws(s) URLs", () => {
	for (const s of [
		"localhost:38281",
		"archipelago.gg:38281",
		"ws://localhost:1",
		"wss://archipelago.gg:65535",
		" 127.0.0.1:38281 ",
		"[::1]:38281",
	])
		expect(serverIssue(s), s).toBeNull();
});

test("server rejects empty, malformed and out-of-range values", () => {
	expect(serverIssue("")).toBe("required");
	expect(serverIssue("   ")).toBe("required");
	expect(serverIssue("localhost")).toBe("format");
	expect(serverIssue("http://localhost:38281")).toBe("format");
	expect(serverIssue("host:port")).toBe("format");
	expect(serverIssue("localhost:99999")).toBe("port");
	expect(serverIssue("localhost:0")).toBe("port");
});
