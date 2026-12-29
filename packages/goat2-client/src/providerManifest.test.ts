import { describe, expect, it } from "vitest";
import type { ServerProviderEntry, ServerProviderModel } from "@goat2/contracts-rs";
import {
  formatContextWindowTokens,
  isCloudProviderEntry,
  isProviderReadyForSelection,
  knownProviderDisplayLabel,
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
  supportsAdditionalWorkspaceFolders,
  supportsAutoCompactWindow,
  supportsProviderFork,
  supportsProviderPlanMode,
} from "./providerManifest.ts";
import {
  sanitizeCatalogFreshness,
  sanitizeProviderAuthFields,
  sanitizeProviderCapabilityManifest,
  sanitizeProviderModel,
} from "./providerSanitize.ts";

describe("providerManifest", () => {
  it("formats context window sizes cleanly", () => {
    expect(formatContextWindowTokens(1_048_576)).toBe("1M");
    expect(formatContextWindowTokens(1_000_000)).toBe("1M");
    expect(formatContextWindowTokens(524_288)).toBe("512K");
    expect(formatContextWindowTokens(200_000)).toBe("200K");
    expect(formatContextWindowTokens(128_000)).toBe("128K");
    expect(formatContextWindowTokens(undefined)).toBeNull();
    expect(formatContextWindowTokens(0)).toBeNull();
  });

  it("derives 5-state login status from manifest, auth, and legacy fallbacks", () => {
    const baseProbe: ServerProviderEntry["probe"] = {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", loginState: "signed_in", source: "subscription_oauth" },
      models: [],
      checkedAt: "2026-12-11T00:00:00Z",
    };
    expect(resolveProviderLoginState({ probe: baseProbe })).toBe("signed_in");
    expect(isProviderReadyForSelection({ enabled: true, probe: baseProbe })).toBe(true);
    expect(isProviderReadyForSelection({ enabled: false, probe: baseProbe })).toBe(false);

    expect(
      resolveProviderLoginState({
        probe: {
          ...baseProbe,
          auth: { status: "authenticated", type: "api-key" },
        },
      }),
    ).toBe("api_key");

    expect(
      resolveProviderLoginState({
        probe: {
          ...baseProbe,
          status: "error",
          auth: { status: "unauthenticated", expired: true },
        },
      }),
    ).toBe("logged_out");

    expect(
      resolveProviderLoginState({
        probe: {
          ...baseProbe,
          installed: false,
          cli: "missing",
          status: "error",
          auth: { status: "unknown" },
        },
      }),
    ).toBe("not_installed");

    expect(
      resolveProviderLoginState({
        probe: {
          ...baseProbe,
          status: "error",
          auth: { status: "unknown" },
        },
      }),
    ).toBe("error");
  });

  it("summarizes model capabilities including Pi thinking and multimodal flags", () => {
    const model: ServerProviderModel = {
      slug: "anthropic/claude-opus-5-5",
      name: "Claude Opus 5.5",
      isCustom: false,
      capabilities: {
        contextWindowTokens: 1_000_000,
        inputModalities: { image: true, pdf: true },
        supportsFastMode: true,
        supportsMultiAgent: true,
        optionDescriptors: [
          {
            type: "select",
            id: "thinking",
            label: "Thinking",
            role: "reasoning",
            options: [
              { id: "low", label: "Low" },
              { id: "high", label: "High", isDefault: true },
            ],
          },
        ],
      },
    };
    const summary = summarizeModelCapabilities(model);
    expect(summary).toEqual({
      contextLabel: "1M",
      hasImage: true,
      hasVideo: false,
      hasAudio: false,
      hasPdf: true,
      hasFast: true,
      hasReasoning: true,
      hasWebSearch: false,
      hasMultiAgent: true,
      isRetiring: false,
    });
  });

  it("recognizes priority serviceTier and additionalSpeedTiers fast/ultrafast in summarizeModelCapabilities", () => {
    // Live codex 0.180.0 advertises serviceTier option id "priority" (even without explicit supportsFastMode).
    const priorityTierModel: ServerProviderModel = {
      slug: "gpt-6.2-sol",
      name: "GPT-6.2-Sol",
      isCustom: false,
      capabilities: {
        contextWindowTokens: 872_000,
        optionDescriptors: [
          {
            type: "select",
            id: "serviceTier",
            label: "Service Tier",
            options: [
              { id: "default", label: "Standard", isDefault: true },
              { id: "priority", label: "Fast", description: "2x speed, increased usage" },
            ],
          },
        ],
      },
    };
    expect(summarizeModelCapabilities(priorityTierModel).hasFast).toBe(true);
    expect(summarizeModelCapabilities(priorityTierModel).contextLabel).toBe("872K");

    // Case-insensitive priority serviceTier option.
    expect(
      summarizeModelCapabilities({
        capabilities: {
          optionDescriptors: [
            {
              type: "select",
              id: "serviceTier",
              label: "Service Tier",
              options: [{ id: "Priority", label: "Fast" }],
            },
          ],
        },
      }).hasFast,
    ).toBe(true);

    // additionalSpeedTiers containing "fast" or "ultrafast" (on model, capabilities, or descriptor).
    expect(
      summarizeModelCapabilities({
        capabilities: null,
        additionalSpeedTiers: ["fast"],
      }).hasFast,
    ).toBe(true);
    expect(
      summarizeModelCapabilities({
        capabilities: {
          additionalSpeedTiers: ["Ultrafast"],
        },
      }).hasFast,
    ).toBe(true);
    expect(
      summarizeModelCapabilities({
        capabilities: {
          optionDescriptors: [
            {
              type: "select",
              id: "additionalSpeedTiers",
              label: "Speed",
              options: [{ id: "fast", label: "Fast" }],
            },
          ],
        },
      }).hasFast,
    ).toBe(true);

    // Non-fast tiers do not falsely report fast mode.
    expect(
      summarizeModelCapabilities({
        capabilities: {
          optionDescriptors: [
            {
              type: "select",
              id: "serviceTier",
              label: "Service Tier",
              options: [
                { id: "default", label: "Standard", isDefault: true },
                { id: "flex", label: "Flex" },
              ],
            },
          ],
        },
        additionalSpeedTiers: ["standard"],
      }).hasFast,
    ).toBe(false);
  });

  it("sanitizes new auth, freshness, model capability, and manifest fields", () => {
    const dropped: string[] = [];
    const auth = sanitizeProviderAuthFields(
      {
        loginState: "api_key",
        source: "byok_api_key",
        planTier: "pro",
        planRequired: false,
        expired: false,
      },
      dropped,
    );
    expect(auth.loginState).toBe("api_key");
    expect(auth.source).toBe("byok_api_key");
    expect(auth.planTier).toBe("pro");
    expect(sanitizeCatalogFreshness("cached", dropped)).toBe("cached");
    expect(resolveCatalogFreshness({
      probe: {
        installed: true,
        version: "1.0.0",
        status: "warning",
        auth: { status: "unauthenticated" },
        models: [],
        catalogFreshness: "cached",
        checkedAt: "2026-12-11T00:00:00Z",
      },
    })).toBe("cached");

    const model = sanitizeProviderModel(
      {
        slug: "m1",
        name: "Model 1",
        isCustom: false,
        capabilities: {
          contextWindowTokens: 524_288,
          maxOutputTokens: 64_000,
          inputModalities: { image: true, video: true },
          supportsReasoning: true,
          supportsFastMode: true,
          supportsWebSearch: true,
          supportsMultiAgent: true,
          retirementAt: "2027-01-01",
          upgradeTargetSlug: "m2",
        },
      },
      dropped,
    );
    expect(model?.capabilities?.contextWindowTokens).toBe(524_288);
    expect(model?.capabilities?.inputModalities).toEqual({ image: true, video: true });
    expect(model?.capabilities?.upgradeTargetSlug).toBe("m2");

    const manifest = sanitizeProviderCapabilityManifest(
      {
        loginState: "signed_in",
        authSource: "subscription_oauth",
        planTier: "pro",
        planRequired: false,
        catalogFreshness: "live",
        supportsPlanMode: true,
        supportsNativeCodeMode: true,
        supportsMcpTools: true,
        supportsSubagents: true,
        supportsModelSwitchInSession: true,
        supportsRuntimeModeSwitchInSession: true,
        supportsNativeResume: true,
        supportsActiveSteering: true,
        supportsFork: true,
        supportsImageInput: true,
        supportsAudioInput: false,
        supportsVideoInput: false,
        supportsPdfInput: true,
        supportsImageGeneration: false,
        supportsVideoGeneration: false,
        supportsWebSearch: true,
        maxContextWindowTokens: 1_000_000,
        supportedRuntimeModes: ["approval-required", "auto-accept-edits", "auto", "full-access"],
      },
      dropped,
    );
    expect(manifest?.supportsPlanMode).toBe(true);
    expect(manifest?.maxContextWindowTokens).toBe(1_000_000);
    expect(dropped).toEqual([]);
  });

  it("matches Rust derive_login_state and resolveCatalogFreshness parity on legacy fallbacks", () => {
    const baseProbe: ServerProviderEntry["probe"] = {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", source: "cloud_iam", type: "bedrock" },
      models: [],
      checkedAt: "2026-12-29T00:00:00Z",
    };
    // Cloud IAM (Bedrock/Vertex/Foundry) is signed_in, not api_key (matches Rust derive_login_state).
    expect(resolveProviderLoginState({ probe: baseProbe })).toBe("signed_in");
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, auth: { status: "authenticated", type: "vertex" } },
      }),
    ).toBe("signed_in");
    // Full derive_auth_source parity with Rust capability_manifest.rs:16-65:
    expect(
      resolveProviderLoginState({
        driver: "opencode",
        probe: { ...baseProbe, auth: { status: "authenticated" } },
      }),
    ).toBe("api_key");
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, auth: { status: "authenticated", label: "Anthropic API key" } },
      }),
    ).toBe("api_key");
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, auth: { status: "authenticated", type: "env_var" } },
      }),
    ).toBe("api_key");
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, auth: { status: "authenticated", type: "apiKey", label: "Vertex AI" } },
      }),
    ).toBe("signed_in");
    // Ready probe with unknown auth falls back to signed_in (not logged_out).
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, status: "ready", auth: { status: "unknown" } },
      }),
    ).toBe("signed_in");
    // planRequired: true counts as signed_in even when auth.status is unknown.
    expect(
      resolveProviderLoginState({
        probe: { ...baseProbe, status: "warning", auth: { status: "unknown", planRequired: true } },
      }),
    ).toBe("signed_in");
    // Empty models with non-ready status still resolves to live (curated_fallback only when curated models are present).
    expect(
      resolveCatalogFreshness({
        probe: { ...baseProbe, status: "warning", models: [] },
      }),
    ).toBe("live");
    expect(
      resolveCatalogFreshness({
        probe: {
          ...baseProbe,
          status: "warning",
          models: [{ slug: "m1", name: "M1", isCustom: false, capabilities: null }],
        },
      }),
    ).toBe("curated_fallback");
  });

  it("preserves Gemini auth flags and open/defaulted runtime modes during sanitization", () => {
    const dropped: string[] = [];
    const auth = sanitizeProviderAuthFields(
      {
        usesGeminiApi: true,
        usesStoredGeminiKey: false,
      },
      dropped,
    );
    expect(auth.usesGeminiApi).toBe(true);
    expect(auth.usesStoredGeminiKey).toBe(false);

    const manifest = sanitizeProviderCapabilityManifest(
      {
        loginState: "signed_in",
        authSource: null,
        planTier: null,
        planRequired: false,
        catalogFreshness: "live",
        supportsPlanMode: true,
        supportsNativeCodeMode: false,
        supportsMcpTools: true,
        supportsSubagents: true,
        supportsModelSwitchInSession: true,
        supportsRuntimeModeSwitchInSession: true,
        supportsNativeResume: true,
        supportsActiveSteering: true,
        supportsFork: false,
        supportsImageInput: true,
        supportsAudioInput: false,
        supportsVideoInput: false,
        supportsPdfInput: true,
        supportsImageGeneration: false,
        supportsVideoGeneration: false,
        supportsWebSearch: true,
      },
      dropped,
    );
    expect(manifest).toBeDefined();
    expect(manifest?.supportedRuntimeModes).toEqual([]);

    const futureManifest = sanitizeProviderCapabilityManifest(
      {
        ...manifest,
        supportedRuntimeModes: ["full-access", "sandbox-strict-v2"],
      },
      dropped,
    );
    expect(futureManifest?.supportedRuntimeModes).toEqual(["full-access", "sandbox-strict-v2"]);
    expect(dropped).toEqual([]);
  });

  it("projects capability-driven auto-compact, fork, plan mode, cloud, additional folders, and display labels", () => {
    expect(supportsAutoCompactWindow({ driver: "claudeAgent" })).toBe(true);
    expect(supportsAutoCompactWindow({ driver: "codex" })).toBe(false);
    expect(supportsAutoCompactWindow({ driver: "antigravity", autoCompactWindow: 400_000 })).toBe(true);
    expect(supportsAutoCompactWindow({ driver: "aside", config: ["autoCompactWindow"] })).toBe(true);

    // Native fork
    expect(
      supportsProviderFork({
        capabilities: {
          threads: { canForkThread: true },
          context: {
            acceptsSyntheticUserContext: false,
            canConsumeHandoffSummaries: false,
            supportsFullThreadHandoff: false,
          },
        } as ServerProviderEntry["capabilities"],
      }),
    ).toBe(true);
    // Portable fork (e.g. Aside / Grok / ACP where native supportsFork is false)
    expect(
      supportsProviderFork({
        capabilityManifest: { supportsFork: false } as ServerProviderEntry["capabilityManifest"],
        capabilities: {
          threads: { canForkThread: false },
          context: {
            acceptsSyntheticUserContext: true,
            canConsumeHandoffSummaries: true,
            supportsFullThreadHandoff: true,
          },
        } as ServerProviderEntry["capabilities"],
      }),
    ).toBe(true);
    // Neither native nor portable
    expect(
      supportsProviderFork({
        capabilityManifest: { supportsFork: false } as ServerProviderEntry["capabilityManifest"],
        capabilities: {
          threads: { canForkThread: false },
          context: {
            acceptsSyntheticUserContext: true,
            canConsumeHandoffSummaries: false,
            supportsFullThreadHandoff: true,
          },
        } as ServerProviderEntry["capabilities"],
      }),
    ).toBe(false);

    expect(
      supportsProviderPlanMode({
        capabilityManifest: { supportsPlanMode: true } as ServerProviderEntry["capabilityManifest"],
      }),
    ).toBe(true);
    expect(
      supportsProviderPlanMode({
        planMode: { supported: false, reason: "unsupported" },
        capabilityManifest: { supportsPlanMode: true } as ServerProviderEntry["capabilityManifest"],
      }),
    ).toBe(false);

    expect(
      isCloudProviderEntry({
        driver: "grokCloud",
        capabilities: { sessions: { executionLocation: "cloud" } } as ServerProviderEntry["capabilities"],
      }),
    ).toBe(true);
    expect(
      isCloudProviderEntry({
        driver: "aside",
        capabilities: { sessions: { executionLocation: "local" } } as ServerProviderEntry["capabilities"],
      }),
    ).toBe(false);

    // Matches Rust thread_change.rs::takes_additional_workspace_roots (7 drivers).
    for (const driver of ["codex", "claudeAgent", "antigravity", "acpRegistry", "muse", "opencode", "aside"]) {
      expect(supportsAdditionalWorkspaceFolders(driver), driver).toBe(true);
    }
    for (const driver of ["grok", "fx", "cursor", "pi", "omo", "mhc", null, undefined]) {
      expect(supportsAdditionalWorkspaceFolders(driver), String(driver)).toBe(false);
    }

    expect(knownProviderDisplayLabel("aside")).toBe("Aside");
    expect(knownProviderDisplayLabel("grok")).toBe("Grok");
    expect(knownProviderDisplayLabel("claudeCloud")).toBe("Claude Cloud");
    expect(knownProviderDisplayLabel("devinCloud")).toBe("Devin Cloud");
    expect(knownProviderDisplayLabel("devin")).toBe("Devin Cloud");
    expect(knownProviderDisplayLabel("acpRegistry")).toBe("ACP Registry");
    expect(knownProviderDisplayLabel("agy")).toBe("Antigravity");
    expect(knownProviderDisplayLabel("omo")).toBe("OmO");
    expect(knownProviderDisplayLabel("mhc")).toBe("mhc");
    expect(knownProviderDisplayLabel("fx")).toBe("fx");
    expect(knownProviderDisplayLabel("muse")).toBe("Muse Code");
    expect(knownProviderDisplayLabel("unknown-custom")).toBeNull();
    // Prototype keys must never resolve to Object.prototype properties.
    expect(knownProviderDisplayLabel("constructor")).toBeNull();
    expect(knownProviderDisplayLabel("toString")).toBeNull();
    expect(knownProviderDisplayLabel("__proto__")).toBeNull();
  });
});
