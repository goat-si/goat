import {
  DEFAULT_SERVER_SETTINGS,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type ServerSettings,
} from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { createModelSelection } from "@goat2/client/runtime/shared/model";
import {
  fallbackTextGenerationModelSelection,
  resolveTextGenerationRoute,
} from "./serverSettingsTextGeneration.ts";

const API = ProviderInstanceId.make("api-fixture");
const CHECKED_AT = "2026-11-17T00:00:00.000Z";
const NOW = Date.parse(CHECKED_AT);
// Memory and review guides need a coding agent, so an API text generator always falls back.
const settings: ServerSettings = {
  ...DEFAULT_SERVER_SETTINGS,
  textGenerators: {
    [API]: {
      kind: "openaiCompatible",
      baseUrl: "https://model.example/v1",
      apiKey: "",
      enabled: true,
    },
  },
  memoryModelSelection: createModelSelection(API, "fixture-model"),
  sourceControlWriterModelSelection: createModelSelection(API, "fixture-model"),
};

const ready = (driver: string, overrides: Partial<ServerProvider> = {}): ServerProvider => ({
  instanceId: ProviderInstanceId.make(driver),
  driver: ProviderDriverKind.make(driver),
  enabled: true,
  installed: true,
  version: null,
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: CHECKED_AT,
  models: [],
  slashCommands: [],
  skills: [],
  ...overrides,
});

const spent: ServerProvider["usageLimits"] = {
  checkedAt: CHECKED_AT,
  windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 100, exhausted: true }],
};

/** Where work saved on the API generator goes when its purpose needs a coding agent. */
const routed = (
  from: ServerSettings,
  providers: ReadonlyArray<ServerProvider>,
  purpose: "summary" | "reviewGuide",
  project: ProjectId | null = null,
) =>
  resolveTextGenerationRoute(from, createModelSelection(API, "fixture-model"), providers, project, NOW, purpose)
    .selection?.instanceId;

describe("text generation fallback candidates", () => {
  it("skips signed-out, uninstalled, errored and usage-exhausted providers", () => {
    const providers = [
      ready("codex", { auth: { status: "unauthenticated" } }),
      ready("claudeAgent", { installed: false }),
      ready("cursor", { status: "error" }),
      ready("grok", { usageLimits: spent }),
      ready("muse"),
      ready("omo"),
      ready("opencode"),
    ];
    const configured: ServerSettings = {
      ...settings,
      providerInstances: Object.fromEntries(
        ["cursor", "grok", "muse", "omo", "opencode"].map((driver) => [
          ProviderInstanceId.make(driver),
          { driver: ProviderDriverKind.make(driver), enabled: true },
        ]),
      ),
    };

    expect(routed(configured, providers, "summary")).toBe(
      ProviderInstanceId.make("opencode"),
    );
  });

  it("keeps a provider whose usage reading is stale and not exhausted", () => {
    const stale: ServerProvider["usageLimits"] = {
      checkedAt: "2026-01-01T00:00:00.000Z",
      windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 40 }],
    };

    expect(routed(settings, [ready("codex", { usageLimits: stale })], "summary")).toBe(ProviderInstanceId.make("codex"));
  });

  it("moves a review guide past a signed-out Codex to Claude", () => {
    const providers = [
      ready("codex", { auth: { status: "unauthenticated" } }),
      ready("claudeAgent"),
    ];

    expect(routed(settings, providers, "reviewGuide")).toBe(
      ProviderInstanceId.make("claudeAgent"),
    );
  });

  it("skips a provider the project turned off", () => {
    const project = ProjectId.make("project-off");
    const withOverride: ServerSettings = {
      ...settings,
      projectSettingsOverrides: {
        [project]: {
          providerInstances: { [ProviderInstanceId.make("codex")]: { enabled: false } },
        },
      },
    };
    const providers = [ready("codex"), ready("claudeAgent")];

    expect(routed(withOverride, providers, "reviewGuide", project)).toBe(ProviderInstanceId.make("claudeAgent"));
    expect(routed(withOverride, providers, "reviewGuide")).toBe(
      ProviderInstanceId.make("codex"),
    );
  });
});

describe("OmO's text generation default", () => {
  it("excludes OmO from memory even when it is the only enabled provider", () => {
    const omo = ProviderInstanceId.make("omo");
    const withOmo: ServerSettings = {
      ...settings,
      providerInstances: { [omo]: { driver: ProviderDriverKind.make("omo"), enabled: true } },
    };
    expect(routed(withOmo, [ready("omo")], "summary")).toBeUndefined();
  });

  it("settings normalization picks OmO's default model", () => {
    const omo = ProviderInstanceId.make("omo");
    expect(fallbackTextGenerationModelSelection({}, (instanceId) => instanceId === omo)).toEqual(
      createModelSelection(omo, "default"),
    );
  });

  it("keeps a saved model whose support an older server does not report, and moves off one that cannot write text", () => {
    const codex = createModelSelection(ProviderInstanceId.make("codex"), "fixture");
    const model = { slug: "fixture", name: "Fixture", isCustom: false, capabilities: null };
    expect(resolveTextGenerationRoute(DEFAULT_SERVER_SETTINGS, codex, [ready("codex", { models: [model] })], null, NOW)).toEqual({
      selection: codex,
      reason: "saved",
    });
    const refused = ready("codex", { models: [{ ...model, supportsTextGeneration: false }] });
    expect(resolveTextGenerationRoute(DEFAULT_SERVER_SETTINGS, codex, [refused], null, NOW).reason).not.toBe("saved");
  });
});
