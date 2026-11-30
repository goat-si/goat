import { describe, expect, it } from "@effect/vitest";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { readPhoneHello } from "./phoneHello.ts";

describe("readPhoneHello", () => {
  it("rejects a hello whose UTF-8 bytes exceed the host limit", async () => {
    const host = makeHostDouble({ hello: { type: "phone_hello", environmentId: "e", label: "é".repeat(4 * 1024 * 1024), phoneId: "p", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" } } });
    await expect(readPhoneHello(host.socket)).rejects.toThrow("limit");
  });
  it("returns the identity and leaves the socket open", async () => {
    const host = makeHostDouble();
    await expect(readPhoneHello(host.socket)).resolves.toEqual({ environmentId: "machine", label: "Machine", phoneId: "phone" });
    expect(host.socket.readyState).toBe(1);
  });
  it("rejects another first frame, a newer protocol and a close", async () => {
    await expect(readPhoneHello(makeHostDouble({ hello: { type: "ping", at: "now" } }).socket)).rejects.toThrow("first frame");
    const newer = { type: "phone_hello", environmentId: "e", label: "l", phoneId: "p", hello: { protocolVersion: 2, minProtocolVersion: 2, capabilities: [], hostVersion: "v" } };
    await expect(readPhoneHello(makeHostDouble({ hello: newer }).socket)).rejects.toThrow("protocol");
    const closing = makeHostDouble();
    const pending = readPhoneHello(closing.socket);
    closing.drop(4401, "refused");
    await expect(pending).rejects.toThrow("4401");
    const silent = makeHostDouble();
    silent.drop(); // closed before the hello microtask
    await expect(readPhoneHello(silent.socket)).rejects.toThrow("already closed");
  });
});
