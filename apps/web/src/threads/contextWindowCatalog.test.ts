import { describe, expect, it } from "vitest";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { providerSupportsManualCompaction, resolveContextWindowFallbackMaxTokens } from "./contextWindowCatalog.ts";

describe("context window catalog", () => {
  it("resolves fallback max tokens neutrally from model capabilities, falling back to capabilityManifest only when model metadata is absent", () => {
    const codex = {
      instanceId: "codex-1",
      driver: "codex",
      capabilityManifest: { maxContextWindowTokens: 400_000 },
      probe: {
        models: [
          { slug: "gpt-6-astra", aliases: ["default"], capabilities: { contextWindowTokens: 272_000 } },
          { slug: "gpt-6-pro", capabilities: { contextWindowTokens: 400_000 } },
          { slug: "gpt-6-mini", capabilities: null },
        ],
      },
    } as unknown as ServerProviderEntry;
    const antigravity = {
      instanceId: "ag-1",
      driver: "antigravity",
      capabilityManifest: { maxContextWindowTokens: 950_000 },
      probe: {
        models: [
          { slug: "gemini-4-neon", aliases: ["default"], capabilities: { contextWindowTokens: 950_000 } },
          { slug: "other", capabilities: null },
        ],
      },
    } as unknown as ServerProviderEntry;
    const unlistedManifestProvider = {
      instanceId: "aside-1",
      driver: "aside",
      capabilityManifest: { maxContextWindowTokens: 200_000 },
      probe: { models: [] },
    } as unknown as ServerProviderEntry;
    const bareAntigravity = {
      instanceId: "ag-bare",
      driver: "antigravity",
      probe: {
        models: [{ slug: "gemini-4-neon", aliases: ["default"], capabilities: null }],
      },
    } as unknown as ServerProviderEntry;

    // Exact model-level capability lookup across providers (and via alias)
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "codex-1", model: "default" }, [codex])).toBe(272_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "codex-1", model: "gpt-6-astra" }, [codex])).toBe(272_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "codex-1", model: "gpt-6-pro" }, [codex])).toBe(400_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "default" }, [antigravity])).toBe(950_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "gemini-4-neon" }, [antigravity])).toBe(950_000);

    // Known model in a multi-model catalog omitting contextWindowTokens must not borrow another model's larger max
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "codex-1", model: "gpt-6-mini" }, [codex])).toBeNull();
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-1", model: "other" }, [antigravity])).toBeNull();

    // Unlisted/custom model (model descriptor absent) falls back cleanly to capabilityManifest.maxContextWindowTokens
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "aside-1", model: "custom-model" }, [unlistedManifestProvider])).toBe(200_000);
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "codex-1", model: "unlisted-custom" }, [codex])).toBe(400_000);

    // No hardcoded gemini-4-neon fallback when both model metadata and capabilityManifest are absent
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-bare", model: "gemini-4-neon" }, [bareAntigravity])).toBeNull();
    expect(resolveContextWindowFallbackMaxTokens({ instanceId: "ag-2", model: "default" }, [antigravity])).toBeNull();
  });
  it("only offers compaction when advertised", () => {
    expect(providerSupportsManualCompaction(null)).toBe(false);
    expect(providerSupportsManualCompaction({ probe: {} })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [] } })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [{ name: "other" }] } })).toBe(false);
    expect(providerSupportsManualCompaction({ probe: { slashCommands: [{ name: "compact" }] } })).toBe(true);
  });
});
