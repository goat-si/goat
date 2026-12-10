import { describe, expect, it } from "vitest";
import type { ServerProviderEntry, ServerProviderModel } from "@goat2/contracts-rs";
import {
  formatContextWindowTokens,
  isProviderReadyForSelection,
  resolveCatalogFreshness,
  resolveProviderLoginState,
  summarizeModelCapabilities,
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
});
