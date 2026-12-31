import { expect, test } from "vitest";
import { serverHost, serverIssue } from "./room-form.tsx";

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

test("the host of a server, whatever its port and scheme", () => {
	for (const s of [
		"archipelago.gg:38281",
		"wss://Archipelago.gg:1/",
		" ws://archipelago.gg:2 ",
	])
		expect(serverHost(s), s).toBe("archipelago.gg");
	expect(serverHost("[::1]:38281")).toBe("[::1]");
	expect(serverHost("archipelago.gg.example.org:38281")).not.toBe(
		"archipelago.gg",
	);
});
