import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  OtlpEndpointCheckInput,
  ServerConfigProviderStatusChangesPayload,
  ServerProvider,
  ServerProviders,
  ServerProviderStatusChange,
  ServerProviderWorkspaceSnapshot,
} from "./server.ts";
import { ForwardCompatibleArray } from "./baseSchemas.ts";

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

describe("server config forward compatibility and security", () => {
  it("keeps full and delta provider codecs compatible with older clients", () => {
    const {
      awaitingFirstCheck: _checking,
      memoryGeneration: _memory,
      modelsRetained: _retained,
      ...legacyFields
    } = ServerProvider.fields;
    const legacyFull = ForwardCompatibleArray(Schema.Struct(legacyFields));
    const {
      awaitingFirstCheck: _deltaChecking,
      memoryGeneration: _deltaMemory,
      modelsRetained: _deltaRetained,
      ...legacyDeltaFields
    } = ServerProviderStatusChange.fields;
    const legacyDelta = ForwardCompatibleArray(Schema.Struct(legacyDeltaFields));
    const oldProvider = decodeServerProvider(baseProviderSnapshot);
    const provider = decodeServerProvider({
      ...baseProviderSnapshot,
      awaitingFirstCheck: true,
      modelsRetained: true,
      memoryGeneration: { summary: false, conflict: false },
    });
    expect(Schema.decodeSync(legacyFull)(encodeServerProviders([provider]))).toEqual([oldProvider]);
    const delta = encodeStatusChanges({
      instanceIds: [provider.instanceId],
      changedInstanceIds: [provider.instanceId],
      providers: [provider],
    });
    expect(Schema.decodeSync(legacyDelta)(delta.providers)).toEqual([oldProvider]);
    expect(decodeServerProviders(Schema.encodeSync(legacyFull)([oldProvider]))).toEqual([
      oldProvider,
    ]);
  });

  it("drops undecodable providers and usage windows without failing siblings", () => {
    const decodedBase = decodeServerProvider(baseProviderSnapshot);
    expect(
      decodeServerProviders([
        baseProviderSnapshot,
        { ...baseProviderSnapshot, instanceId: "future", status: "some-future-status" },
      ]),
    ).toEqual([decodedBase]);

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

  it("decodes workspace snapshots across peers with and without folder model catalogs", () => {
    const projectModel = { slug: "uni/medium-gpt", name: "Medium GPT", isCustom: false };
    const snapshot = { cwd: "/project", checkedAt: "2026-04-10T00:00:00.000Z", skills: [] };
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
    const withRemoved = { ...newer, models: [{ ...projectModel, capabilities: null }] };
    expect(
      decodeServerProvider({ ...baseProviderSnapshot, workspaceSnapshots: [withRemoved] }),
    ).toMatchObject({ workspaceSnapshots: [{ removedModels: ["uni/small-gpt"] }] });
    expect(
      decodeServerProvider({
        ...baseProviderSnapshot,
        workspaceSnapshots: [{ ...snapshot, slashCommands: [] }],
      }).workspaceSnapshots?.[0]?.models,
    ).toBeUndefined();
  });

  it("accepts HTTP/HTTPS OTLP receivers only and rejects file/data/schemeless URLs", () => {
    const decode = Schema.decodeUnknownSync(OtlpEndpointCheckInput);
    expect(decode({ signal: "traces", url: "https://collector.example.com/v1/traces" }).url).toBe(
      "https://collector.example.com/v1/traces",
    );
    for (const url of ["data:text/plain,ok", "file:///etc/hosts", "collector:4318/v1/traces"]) {
      expect(() => decode({ signal: "traces", url })).toThrow();
    }
  });
});
