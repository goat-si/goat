import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { OpenCodexRouteState } from "./codexRoute.ts";
import { ExecutionEnvironmentDescriptor } from "./environment.ts";
import {
  OtlpEndpointCheckInput,
  resolveEnvironmentMachineKind,
  ServerConfigProviderStatusChangesPayload,
  ServerObservability,
  ServerSelfUpdateInput,
  ServerProvider,
  ServerProviders,
  ServerProviderModel,
  ServerProviderStatusChange,
  ServerProviderWorkspaceSnapshot,
} from "./server.ts";
import { ServerSettings } from "./settings.ts";
import { ForwardCompatibleArray } from "./baseSchemas.ts";

const decodeServerSelfUpdateInput = Schema.decodeSync(ServerSelfUpdateInput);
const decodeServerProvider = Schema.decodeUnknownSync(ServerProvider);
const decodeServerProviders = Schema.decodeUnknownSync(ServerProviders);
const encodeServerProviders = Schema.encodeSync(ServerProviders);
const encodeStatusChanges = Schema.encodeSync(ServerConfigProviderStatusChangesPayload);

const baseProviderSnapshot = {
  instanceId: "codex",
  driver: "codex",
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-04-10T00:00:00.000Z",
  models: [],
};

describe("ServerProvider", () => {
  it("accepts retained catalogs across old and new provider codecs", () => {
    const { modelsRetained: _retained, ...legacyFields } = ServerProvider.fields;
    const legacy = Schema.Struct(legacyFields);
    const decodeLegacy = Schema.decodeUnknownSync(legacy);
    const encode = Schema.encodeSync(ServerProvider);
    const older = decodeServerProvider(baseProviderSnapshot);
    const current = decodeServerProvider({ ...baseProviderSnapshot, modelsRetained: true });
    expect(older.modelsRetained).toBeUndefined();
    expect(decodeServerProvider(encode(current)).modelsRetained).toBe(true);
    expect(decodeLegacy(encode(current))).toEqual(older);
  });
  it("older full and delta provider codecs keep rows with generation readiness fields", () => {
    const {
      awaitingFirstCheck: _checking,
      memoryGeneration: _memory,
      ...legacyFields
    } = ServerProvider.fields;
    const legacyFull = ForwardCompatibleArray(Schema.Struct(legacyFields));
    const {
      awaitingFirstCheck: _deltaChecking,
      memoryGeneration: _deltaMemory,
      ...legacyDeltaFields
    } = ServerProviderStatusChange.fields;
    const legacyDelta = ForwardCompatibleArray(Schema.Struct(legacyDeltaFields));
    const oldProvider = decodeServerProvider(baseProviderSnapshot);
    const provider = decodeServerProvider({
      ...baseProviderSnapshot,
      awaitingFirstCheck: true,
      memoryGeneration: { summary: false, conflict: false },
    });
    expect(Schema.decodeSync(legacyFull)(encodeServerProviders([provider]))).toEqual([oldProvider]);
    const payload = {
      instanceIds: [provider.instanceId],
      changedInstanceIds: [provider.instanceId],
      providers: [provider],
    };
    const delta = encodeStatusChanges(payload);
    expect(Schema.decodeSync(legacyDelta)(delta.providers)).toEqual([oldProvider]);
    expect(decodeServerProviders(Schema.encodeSync(legacyFull)([oldProvider]))).toEqual([
      oldProvider,
    ]);
  });

  it("preserves installed-version presence through the provider wire codec", () => {
    const encode = Schema.encodeSync(ServerProvider);
    for (const installation of [{}, { installedVersion: null }, { installedVersion: "1.2.3" }]) {
      const decoded = decodeServerProvider({ ...baseProviderSnapshot, ...installation });
      const wire = JSON.parse(JSON.stringify(encode(decoded)));
      expect(wire).toMatchObject({ version: "1.0.0", ...installation });
      expect(Object.hasOwn(wire, "installedVersion")).toBe(
        Object.hasOwn(installation, "installedVersion"),
      );
      expect(decodeServerProvider(wire)).toEqual(decoded);
    }
  });
});

describe("server config forward compatibility", () => {
  it("drops providers this build cannot decode instead of failing the whole array", () => {
    const decodedBase = decodeServerProvider(baseProviderSnapshot);

    const parsed = decodeServerProviders([
      baseProviderSnapshot,
      { ...baseProviderSnapshot, instanceId: "future", status: "some-future-status" },
    ]);

    expect(parsed).toEqual([decodedBase]);
  });

  it("drops usage windows this build cannot decode instead of failing the provider", () => {
    const parsed = decodeServerProvider({
      ...baseProviderSnapshot,
      usageLimits: {
        checkedAt: "2026-04-10T00:00:00.000Z",
        windows: [
          { id: "primary", kind: "session", label: "Session", usedPercent: 12 },
          { id: "future", kind: "some-future-kind", label: "Future", usedPercent: 1 },
          { id: "bad", kind: "weekly", label: "Weekly", usedPercent: 120 },
        ],
      },
    });

    expect(parsed.usageLimits?.windows).toEqual([
      { id: "primary", kind: "session", label: "Session", usedPercent: 12 },
    ]);
  });
});

describe("provider workspace snapshot models", () => {
  const projectModel = { slug: "uni/medium-gpt", name: "Medium GPT", isCustom: false };
  const snapshot = { cwd: "/project", checkedAt: "2026-04-10T00:00:00.000Z", skills: [] };

  it("decodes both ways between peers with and without a folder's own model catalog", () => {
    const {
      models: _models,
      removedModels: _removedModels,
      modelsPending: _pending,
      ...olderFields
    } = ServerProviderWorkspaceSnapshot.fields;
    const decodeOlderSnapshot = Schema.decodeUnknownSync(Schema.Struct(olderFields));
    const newer = {
      ...snapshot,
      slashCommands: [],
      models: [projectModel],
      removedModels: ["uni/small-gpt"],
      modelsPending: true,
    };
    expect(decodeOlderSnapshot(newer)).not.toHaveProperty("models");
    expect(decodeOlderSnapshot(newer)).not.toHaveProperty("removedModels");
    const withRemoved = { ...newer, models: [{ ...projectModel, capabilities: null }] };
    expect(
      decodeServerProvider({ ...baseProviderSnapshot, workspaceSnapshots: [withRemoved] }),
    ).toMatchObject({ workspaceSnapshots: [{ removedModels: ["uni/small-gpt"] }] });

    const fromOlderServer = decodeServerProvider({
      ...baseProviderSnapshot,
      workspaceSnapshots: [{ ...snapshot, slashCommands: [] }],
    });
    expect(fromOlderServer.workspaceSnapshots?.[0]?.models).toBeUndefined();
    expect(fromOlderServer.workspaceSnapshots?.[0]?.removedModels).toBeUndefined();
    expect(fromOlderServer.workspaceSnapshots?.[0]?.modelsPending).toBeUndefined();
  });

  it("rejects a snapshot whose pending flag is not a boolean", () => {
    expect(() =>
      decodeServerProvider({
        ...baseProviderSnapshot,
        workspaceSnapshots: [{ ...snapshot, slashCommands: [], modelsPending: "yes" }],
      }),
    ).toThrow();
  });
});

describe("provider skill harness metadata", () => {
  it("survives decoding in the machine list and in workspace snapshots, and stays optional", () => {
    const legacy = { name: "lint", path: "/skills/lint", enabled: true };
    const skill = {
      ...legacy,
      source: "agents",
      harnessId: "grok",
      alsoIn: ["codex", "builtin"],
      alsoInHarnesses: ["codex", "pi"],
      pluginName: "quality-tools",
      aliases: ["quality-tools:lint"],
    };
    const provider = decodeServerProvider({
      ...baseProviderSnapshot,
      skills: [skill, legacy],
      workspaceSnapshots: [
        { cwd: "/repo", checkedAt: baseProviderSnapshot.checkedAt, slashCommands: [], skills: [skill] },
      ],
    });
    expect(provider.skills).toEqual([skill, legacy]);
    expect(provider.workspaceSnapshots?.[0]?.skills).toEqual([skill]);
  });
});

describe("provider model text generation flag", () => {
  const model = { slug: "demo/demo-model", name: "Demo", isCustom: false, capabilities: null };

  it("decodes both ways between peers with and without supportsTextGeneration", () => {
    const fromOlderServer = decodeServerProvider({ ...baseProviderSnapshot, models: [model] });
    expect(fromOlderServer.models[0]?.supportsTextGeneration).toBeUndefined();

    const newer = { ...model, supportsTextGeneration: false };
    expect(
      decodeServerProvider({ ...baseProviderSnapshot, models: [newer] }).models[0]
        ?.supportsTextGeneration,
    ).toBe(false);
    const { supportsTextGeneration: _flag, ...olderFields } = ServerProviderModel.fields;
    const decodeOlderModel = Schema.decodeUnknownSync(Schema.Struct(olderFields));
    expect(decodeOlderModel(newer)).toEqual(model);
  });

  it("rejects a model whose text generation flag is not a boolean", () => {
    expect(() =>
      decodeServerProvider({
        ...baseProviderSnapshot,
        models: [{ ...model, supportsTextGeneration: "no" }],
      }),
    ).toThrow();
  });
});

describe("ServerObservability", () => {
  const decodeServerObservability = Schema.decodeUnknownSync(ServerObservability);

  it("rejects an unknown endpoint source", () => {
    expect(() =>
      decodeServerObservability({
        logsDirectoryPath: "/tmp/t3/logs",
        localTracingEnabled: true,
        otlpTracesUrl: "https://collector.example.com/v1/traces",
        otlpTracesSource: "cli",
        otlpTracesEnabled: true,
        otlpMetricsEnabled: false,
      }),
    ).toThrow();
  });
});

describe("resolveEnvironmentMachineKind", () => {
  const decodeDescriptor = Schema.decodeUnknownSync(ExecutionEnvironmentDescriptor);
  const decodeSettings = Schema.decodeUnknownSync(ServerSettings);
  const descriptor = (platform: Record<string, unknown>) =>
    decodeDescriptor({
      environmentId: "env-1",
      label: "Box",
      platform: { os: "linux", arch: "x64", ...platform },
      serverVersion: "1.0.0",
      capabilities: {},
    });

  it("prefers the user's pick over what the server detected", () => {
    expect(
      resolveEnvironmentMachineKind({
        environment: descriptor({ machine: "mac-mini" }),
        settings: decodeSettings({ environmentIcon: "laptop" }),
      }),
    ).toBe("laptop");
  });

  it("drops a machine kind this build does not know instead of failing the descriptor", () => {
    const parsed = descriptor({ machine: "toaster" });

    expect(parsed.platform.machine).toBeUndefined();
    expect(
      resolveEnvironmentMachineKind({ environment: parsed, settings: decodeSettings({}) }),
    ).toBe("server");
  });
});

describe("OtlpEndpointCheckInput", () => {
  const decode = Schema.decodeUnknownSync(OtlpEndpointCheckInput);

  it("accepts HTTP receivers only", () => {
    expect(decode({ signal: "traces", url: "https://collector.example.com/v1/traces" }).url).toBe(
      "https://collector.example.com/v1/traces",
    );
    for (const url of ["data:text/plain,ok", "file:///etc/hosts", "collector:4318/v1/traces"]) {
      expect(() => decode({ signal: "traces", url })).toThrow();
    }
  });
});

const providerCodec = Schema.toCodecJson(ServerProvider);
const encodeProvider = Schema.encodeSync(providerCodec);
const decodeProvider = Schema.decodeUnknownSync(providerCodec);

describe("OpenCodex Home routing", () => {
  it("accepts legacy provider snapshots without a Codex route", () => {
    const provider = decodeServerProvider(baseProviderSnapshot);
    expect(provider.codexRoute).toBeUndefined();
    expect(decodeProvider(JSON.parse(JSON.stringify(encodeProvider(provider))))).toEqual(provider);
  });

  it.each(OpenCodexRouteState.literals)("round-trips every OpenCodex route state (%s)", (state) => {
    const codexRoute = {
      modelRoute: "opencodex",
      effectiveBaseUrl: "http://127.0.0.1:10100/v1",
      state,
      ...(state === "home" ? { homeLabel: "home-mac" } : {}),
      ...(state === "failed" ? { reason: "Home is unavailable." } : {}),
    };
    const provider = decodeServerProvider({ ...baseProviderSnapshot, codexRoute });
    expect(decodeProvider(JSON.parse(JSON.stringify(encodeProvider(provider)))).codexRoute).toEqual(
      codexRoute,
    );
  });

  it("does not accept an unknown route state as connected", () => {
    expect(() =>
      decodeServerProvider({
        ...baseProviderSnapshot,
        codexRoute: { modelRoute: "opencodex", state: "future_state" },
      }),
    ).toThrow();
  });

  it("represents a verified default endpoint without Home state", () => {
    const codexRoute = { modelRoute: "default", effectiveBaseUrl: "https://api.openai.com/v1" };
    expect(decodeServerProvider({ ...baseProviderSnapshot, codexRoute }).codexRoute).toEqual(
      codexRoute,
    );
  });
});

describe("ServerSelfUpdateInput", () => {
  it.each([undefined, false, true])(
    "accepts old clients and explicit confirmation=%s",
    (confirmation) => {
      const input = {
        targetVersion: "1.1.0",
        ...(confirmation === undefined ? {} : { confirmReplacement: confirmation }),
      };
      expect(decodeServerSelfUpdateInput(input)).toEqual(input);
    },
  );
});

it("keeps ACP structured model capability optional for older peers", () => {
  const { supportsStructuredCustomModels: _ignored, ...oldFields } = ServerProvider.fields;
  const oldDecode = Schema.decodeUnknownSync(Schema.Struct(oldFields));
  const current = decodeServerProvider({
    ...baseProviderSnapshot,
    supportsStructuredCustomModels: true,
  });
  expect(current.supportsStructuredCustomModels).toBe(true);
  expect(oldDecode(current).driver).toBe(current.driver);
  expect(decodeServerProvider(baseProviderSnapshot).supportsStructuredCustomModels).toBeUndefined();
});
