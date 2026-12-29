import { describe, expect, it } from "vitest";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import {
  isProviderReadyForSelection,
  knownProviderDisplayLabel,
  resolveCatalogFreshness,
  resolveProviderLoginState,
  supportsAdditionalWorkspaceFolders,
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
  const probe: ServerProviderEntry["probe"] = {
    installed: true, version: "1.0.0", status: "ready", models: [],
    auth: { status: "authenticated", loginState: "signed_in", source: "subscription_oauth" },
    checkedAt: "2026-12-11T00:00:00Z",
  };
  const login = (fields: Partial<ServerProviderEntry["probe"]>, driver?: string) =>
    resolveProviderLoginState({ probe: { ...probe, ...fields }, driver });

  it("derives 5-state login status from manifest, auth, and legacy fallbacks", () => {
    expect(resolveProviderLoginState({ probe })).toBe("signed_in");
    expect(isProviderReadyForSelection({ enabled: true, probe })).toBe(true);
    expect(isProviderReadyForSelection({ enabled: false, probe })).toBe(false);

    expect(login({ auth: { status: "authenticated", type: "api-key" } })).toBe("api_key");
    expect(login({ status: "error", auth: { status: "unauthenticated", expired: true } })).toBe("logged_out");
    const failed = { status: "error", auth: { status: "unknown" } } as const;
    expect(login({ ...failed, installed: false, cli: "missing" })).toBe("not_installed");
    expect(login(failed)).toBe("error");
  });

  const manifestFields = {
    loginState: "signed_in", authSource: null, planTier: null, planRequired: false, catalogFreshness: "live",
    supportsPlanMode: true, supportsNativeCodeMode: false, supportsMcpTools: true, supportsSubagents: true,
    supportsModelSwitchInSession: true, supportsRuntimeModeSwitchInSession: true,
    supportsNativeResume: true, supportsActiveSteering: true, supportsFork: false,
    supportsImageInput: true, supportsAudioInput: false, supportsVideoInput: false, supportsPdfInput: true,
    supportsImageGeneration: false, supportsVideoGeneration: false, supportsWebSearch: true,
  } as const;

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
      probe: { ...probe, status: "warning", auth: { status: "unauthenticated" }, catalogFreshness: "cached" },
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
        ...manifestFields, authSource: "subscription_oauth", planTier: "pro",
        supportsNativeCodeMode: true, supportsFork: true,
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
    const authenticated = { status: "authenticated" } as const;
    const cloud = { ...authenticated, source: "cloud_iam", type: "bedrock" } as const;
    expect(login({ auth: cloud })).toBe("signed_in");
    expect(login({ auth: { ...authenticated, type: "vertex" } })).toBe("signed_in");
    expect(login({ auth: authenticated }, "opencode")).toBe("api_key");
    expect(login({ auth: { ...authenticated, label: "Anthropic API key" } })).toBe("api_key");
    expect(login({ auth: { ...authenticated, type: "env_var" } })).toBe("api_key");
    expect(login({ auth: { ...authenticated, type: "apiKey", label: "Vertex AI" } })).toBe("signed_in");
    expect(login({ auth: { status: "unknown" } })).toBe("signed_in");
    expect(login({ status: "warning", auth: { status: "unknown", planRequired: true } })).toBe("signed_in");

    const warning = { ...probe, auth: cloud, status: "warning" } as const;
    expect(resolveCatalogFreshness({ probe: warning })).toBe("live");
    const models = [{ slug: "m1", name: "M1", isCustom: false, capabilities: null }];
    expect(resolveCatalogFreshness({ probe: { ...warning, models } })).toBe("curated_fallback");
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

    const manifest = sanitizeProviderCapabilityManifest({ ...manifestFields }, dropped);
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

  it("checks native and portable fork requirements", () => {
    const capabilities = (canForkThread: boolean, canConsumeHandoffSummaries: boolean) => ({
      threads: { canForkThread },
      context: {
        acceptsSyntheticUserContext: !canForkThread,
        canConsumeHandoffSummaries,
        supportsFullThreadHandoff: !canForkThread,
      },
    }) as ServerProviderEntry["capabilities"];
    const capabilityManifest = { supportsFork: false } as ServerProviderEntry["capabilityManifest"];
    expect(supportsProviderFork({ capabilities: capabilities(true, false) })).toBe(true);
    expect(supportsProviderFork({ capabilityManifest, capabilities: capabilities(false, true) })).toBe(true);
    expect(supportsProviderFork({ capabilityManifest, capabilities: capabilities(false, false) })).toBe(false);
  });

  it("honors an explicit plan mode refusal over the manifest", () => {
    expect(
      supportsProviderPlanMode({
        planMode: { supported: false, reason: "unsupported" },
        capabilityManifest: { supportsPlanMode: true } as ServerProviderEntry["capabilityManifest"],
      }),
    ).toBe(false);
  });

  it("matches workspace root support across drivers", () => {
    // Matches Rust thread_change.rs::takes_additional_workspace_roots (7 drivers).
    for (const driver of ["codex", "claudeAgent", "antigravity", "acpRegistry", "muse", "opencode", "aside"]) {
      expect(supportsAdditionalWorkspaceFolders(driver), driver).toBe(true);
    }
    for (const driver of ["grok", "fx", "cursor", "pi", "omo", "mhc", null, undefined]) {
      expect(supportsAdditionalWorkspaceFolders(driver), String(driver)).toBe(false);
    }
  });

  it("rejects unknown and inherited provider names", () => {
    expect(knownProviderDisplayLabel("unknown-custom")).toBeNull();
    // Prototype keys must never resolve to Object.prototype properties.
    expect(knownProviderDisplayLabel("constructor")).toBeNull();
    expect(knownProviderDisplayLabel("toString")).toBeNull();
    expect(knownProviderDisplayLabel("__proto__")).toBeNull();
  });
});
