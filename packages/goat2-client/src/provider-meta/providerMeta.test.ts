import { describe, expect, it } from "vitest";
import * as meta from "./index.ts";

describe("provider metadata", () => {
  it("rejects duplicate drivers and handles missing lookups", () => {
    const entry = { driverKind: "test", label: "Test" };
    const registry = meta.makeProviderClientRegistry([entry]);
    expect(registry.get("test")).toBe(entry);
    expect(registry.get(undefined)).toBeUndefined();
    expect(registry.get("missing")).toBeUndefined();
    expect(() => meta.makeProviderClientRegistry([entry, entry])).toThrow(
      "Provider driver 'test' is defined more than once.",
    );
  });

  it("has a distinct driver for every provider", () => {
    const clients = [meta.cursorClient, meta.cursorCloudClient, meta.claudeCloudClient,
      meta.grokClient, meta.fxClient, meta.museClient, meta.openCodeClient, meta.piClient,
      meta.omoClient, meta.mhcClient, meta.acpRegistryClient, meta.devinCloudClient];
    expect(new Set(clients.map((client) => client.driverKind)).size).toBe(clients.length);
  });

  it("recognizes only the local MiniMax Code ACP command", () => {
    const settings = { source: "local", commandPath: "/installed/mcode ", commandArgs: ["acp"] };
    expect(meta.isMiniMaxCode(settings)).toBe(true);
    expect(meta.isMiniMaxCode(null)).toBe(false);
    expect(meta.isMiniMaxCode({ ...settings, source: "registry" })).toBe(false);
    expect(meta.isMiniMaxCode({ ...settings, commandPath: "other" })).toBe(false);
    expect(meta.isMiniMaxCode({ ...settings, commandArgs: ["acp", "extra"] })).toBe(false);
  });
});
