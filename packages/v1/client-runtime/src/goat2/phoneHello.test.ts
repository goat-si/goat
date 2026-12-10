import { describe, expect, it } from "@effect/vitest";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { readPhoneHello } from "@goat2/client/phone-hello";

describe("readPhoneHello", () => {
  it("rejects a hello whose UTF-8 bytes exceed the host limit", async () => {
    const host = makeHostDouble({ hello: { type: "phone_hello", environmentId: "e", label: "é".repeat(4 * 1024 * 1024), phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" } } });
    await expect(readPhoneHello(host.socket)).rejects.toThrow("limit");
  });
  it("returns the identity and leaves the socket open", async () => {
    const host = makeHostDouble();
    await expect(readPhoneHello(host.socket)).resolves.toEqual({ environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz" });
    expect(host.socket.readyState).toBe(1);
  });
  it("rejects another first frame, a newer protocol and a close", async () => {
    await expect(readPhoneHello(makeHostDouble({ hello: { type: "ping", at: "now" } }).socket)).rejects.toThrow("first frame");
    const newer = { type: "phone_hello", environmentId: "e", label: "l", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 2, minProtocolVersion: 2, capabilities: [], hostVersion: "v" } };
    await expect(readPhoneHello(makeHostDouble({ hello: newer }).socket)).rejects.toThrow("Update this app");
    const older = { ...newer, hello: { ...newer.hello, protocolVersion: 0, minProtocolVersion: 0 } };
    await expect(readPhoneHello(makeHostDouble({ hello: older }).socket)).rejects.toThrow("Update GOAT on the host");
    const closing = makeHostDouble();
    const pending = readPhoneHello(closing.socket);
    closing.drop(4401, "refused");
    await expect(pending).rejects.toThrow("4401");
    const silent = makeHostDouble();
    silent.drop(); // closed before the hello microtask
    await expect(readPhoneHello(silent.socket)).rejects.toThrow("already closed");
  });
});

import { decodePhoneHello } from "./frames.ts";
describe("decodePhoneHello reads the optional push advertisement tolerantly", () => {
  const base = { type: "phone_hello", environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" } };
  it("keeps a push object with string baseUrl and accountId", () => {
    expect(decodePhoneHello({ ...base, push: { baseUrl: "https://push.example.test", accountId: "acct", extra: 1 } })?.push).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct",
    });
  });
  it("drops a malformed push and still accepts the hello", () => {
    for (const push of [null, "https://push.example.test", { baseUrl: 1, accountId: "a" }, { baseUrl: "https://p", accountId: "" }, { baseUrl: "x".repeat(2049), accountId: "a" }]) {
      const hello = decodePhoneHello({ ...base, push });
      expect(hello, JSON.stringify(push)).toBeDefined();
      expect(hello && "push" in hello, JSON.stringify(push)).toBe(false);
    }
    expect(decodePhoneHello(base) && "push" in decodePhoneHello(base)!).toBe(false);
  });
  it("keeps a well-formed relay entitlement and drops a malformed one without dropping the target", () => {
    const entitlement = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0In0.c2ln";
    expect(decodePhoneHello({ ...base, push: { baseUrl: "https://push.example.test", accountId: "acct", entitlement } })?.push).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct",
      entitlement,
    });
    for (const bad of [1, "", "has space", "a".repeat(8193), "a\nb"]) {
      expect(decodePhoneHello({ ...base, push: { baseUrl: "https://push.example.test", accountId: "acct", entitlement: bad } })?.push, JSON.stringify(bad)).toEqual({
        baseUrl: "https://push.example.test",
        accountId: "acct",
      });
    }
  });
});

describe("decodePhoneHello follows the host's serde rules", () => {
  const ok = { type: "phone_hello", environmentId: "dev-1.a_b", label: "  Mac Studio\t", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 2, minProtocolVersion: 1, capabilities: ["x"], hostVersion: " 2.0 " }, extra: true };
  it("trims label and hostVersion, ignores unknown fields", () => {
    expect(decodePhoneHello(ok)).toEqual({ type: "phone_hello", environmentId: "dev-1.a_b", label: "Mac Studio", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 2, minProtocolVersion: 1, capabilities: ["x"], hostVersion: "2.0" } });
  });
  it("rejects what serde rejects", () => {
    for (const bad of [
      { environmentId: "-lead" }, { environmentId: "a b" }, { environmentId: "a".repeat(257) },
      { phoneId: "phone" }, { phoneId: "ABCDEFGHIJKLMNOPQRSTUVWXYZ" }, { phoneId: "abcdefghijklmnopqrstuvwxy1" },
      { label: "   " }, { label: "a\u0007b" }, { label: "a\u2028b" }, { label: "😀".repeat(129) },
      { hello: { ...ok.hello, minProtocolVersion: 3 } }, { hello: { ...ok.hello, protocolVersion: -1 } },
    ]) expect(decodePhoneHello({ ...ok, ...bad }), JSON.stringify(bad)).toBeUndefined();
    // 128 astral characters = 256 UTF-16 units: allowed
    expect(decodePhoneHello({ ...ok, label: "😀".repeat(128) })).toBeDefined();
  });

  it("decodes optional trustLevel and scopes and rejects malformed values", () => {
    const withGrants = {
      ...ok,
      trustLevel: "owner",
      scopes: ["orchestration:read", "filesystem:read", "future:scope"],
    };
    expect(decodePhoneHello(withGrants)).toEqual({
      type: "phone_hello",
      environmentId: "dev-1.a_b",
      label: "Mac Studio",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
      hello: { protocolVersion: 2, minProtocolVersion: 1, capabilities: ["x"], hostVersion: "2.0" },
      trustLevel: "owner",
      scopes: ["orchestration:read", "filesystem:read", "future:scope"],
    });
    expect(decodePhoneHello({ ...ok, scopes: [] })).toMatchObject({ scopes: [] });
    for (const bad of [
      { trustLevel: null },
      { trustLevel: "admin" },
      { scopes: null },
      { scopes: "orchestration:read" },
      { scopes: [123] },
      { scopes: ["no-colon"] },
      { scopes: ["orchestration:read", "orchestration:read"] },
    ]) {
      expect(decodePhoneHello({ ...ok, ...bad }), JSON.stringify(bad)).toBeUndefined();
    }
  });
});
