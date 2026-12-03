import { describe, expect, it } from "vitest";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { providerSupportsManualCompaction, resolveContextWindowFallbackMaxTokens } from "./contextWindowCatalog.ts";

describe("context window catalog", () => {
  it("resolves Neon and its alias only on the matching Antigravity instance", () => {
    const entry = { instanceId: "ag-1", driver: "antigravity", probe: { models: [
      { slug: "gemini-4-neon", aliases: ["default"] }, { slug: "other" },
    ] } } as unknown as ServerProviderEntry;
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "default" }, [entry])).toBe(950_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "gemini-4-neon" }, [entry])).toBe(950_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "other" }, [entry])).toBeNull();
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-2", model: "default" }, [entry])).toBeNull();
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "default" }, [{ ...entry, driver: "codex" }])).toBeNull();
  });
  it("only offers compaction when advertised", () => {
    expect(providerSupportsManualCompaction(null)).toBe(false);
    expect(providerSupportsManualCompaction({ probe: {} })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [] } })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [{ name: "other" }] } })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [{ name: "compact" }] } })).toBe(true);
  });
});
