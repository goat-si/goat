import { SETTINGS_ACCESS } from "./agentSurface/settingsAccess.ts";
import { MemoryHubSettings, MemoryHubSettingsUpdateInput } from "./memory.ts";
import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import { type CommandId, ProjectId } from "./baseSchemas.ts";
import {
  ClientSettingsSchema,
  DEFAULT_SERVER_SETTINGS,
  globalIdleCompaction,
  requiredScopesForProjectMutation,
  requiredScopesForServerSettingsPatch,
  ServerSettings,
  ServerSettingsPatch,
  withIdleCompaction,
} from "./settings.ts";

const decodeClientSettings = Schema.decodeUnknownSync(ClientSettingsSchema);
const encodeClientSettings = Schema.encodeSync(ClientSettingsSchema);
const decodeServerSettings = Schema.decodeUnknownSync(ServerSettings);
const decodeServerSettingsPatch = Schema.decodeUnknownSync(ServerSettingsPatch);
const encodeServerSettings = Schema.encodeSync(ServerSettings);
const decodeMemoryHubSettings = Schema.decodeSync(MemoryHubSettings);
const decodeUnknownMemoryHubSettings = Schema.decodeUnknownSync(MemoryHubSettings);
const decodeMemoryHubSettingsUpdate = Schema.decodeSync(MemoryHubSettingsUpdateInput);

describe("security and permission guards in settings", () => {
  it("defaults blocked browser hosts to empty and rejects non-host URLs, paths, and bad ports", () => {
    expect(decodeServerSettings({}).blockedBrowserHosts).toEqual([]);
    expect(
      decodeServerSettingsPatch({
        blockedBrowserHosts: [
          " EXAMPLE.COM. ",
          "[2001:0db8::1]",
          "example.com:443",
          "[2001:db8::1]:8080",
        ],
      }),
    ).toEqual({
      blockedBrowserHosts: ["example.com", "[2001:db8::1]", "example.com", "[2001:db8::1]"],
    });
    for (const host of [
      "",
      "https://example.com",
      "example.com:abc",
      "example.com:99999",
      "example.com/path",
    ]) {
      expect(() => decodeServerSettingsPatch({ blockedBrowserHosts: [host] })).toThrow();
    }
  });

  it.each(["vaultFenceEnabled", "enforceWorkspaceTransferInFullAccess"] as const)(
    "keeps %s off by default and person-only in SETTINGS_ACCESS",
    (key) => {
      expect(decodeServerSettings({})[key]).toBe(false);
      for (const invalid of [null, "true", 1]) {
        expect(() => decodeServerSettingsPatch({ [key]: invalid })).toThrow();
      }
      expect(SETTINGS_ACCESS[key].access).toBe("person");
    },
  );

  it("adds settings:write scope only when a project mutation carries scripts", () => {
    const projectId = "project-1" as ProjectId;
    const commandId = "command-1" as CommandId;
    expect(
      requiredScopesForProjectMutation({ type: "project.update", commandId, projectId }),
    ).toEqual(["orchestration:operate"]);
    expect(
      requiredScopesForProjectMutation({
        type: "project.update",
        commandId,
        projectId,
        scripts: [],
      }),
    ).toEqual(["orchestration:operate", "settings:write"]);
  });

  it("rejects credentials, query, path, fragment, nonloopback HTTP, and reserved memory fields in generic patches", () => {
    const member = {
      mode: "member",
      hubEnvironmentId: "env",
      endpoint: "https://hub.invalid",
      secretName: "memory-hub-member",
      memorySpaceId: null,
    } as const;
    for (const endpoint of [
      "https://user:pass@hub.invalid",
      "https://hub.invalid?x=y",
      "http://hub.invalid",
      "https://hub.invalid/path",
      "https://hub.invalid#secret",
    ])
      expect(() => decodeMemoryHubSettings({ ...member, endpoint })).toThrow();
    expect(
      decodeMemoryHubSettingsUpdate({
        requestId: "00000000-0000-4000-8000-000000000001",
        expectedVersion: 0,
        action: "configure",
        settings: { mode: "disabled" },
      }),
    ).toMatchObject({ settings: { mode: "disabled" } });
    expect(() =>
      decodeUnknownMemoryHubSettings({ mode: "disabled", endpoint: "https://old.invalid" }),
    ).toThrow();
    for (const raw of [
      { memoryHub: { mode: "disabled" } },
      { memoryHubVersion: 1 },
      { memoryHubProvenance: null },
      { memoryOwnerSourceReadPolicy: {} },
      { memoryOwnerSourceReadPolicyVersion: 0 },
    ])
      expect(() => decodeServerSettingsPatch(raw)).toThrow();
    for (const enabled of [true, false])
      expect(requiredScopesForServerSettingsPatch({ enableAgentMemoryAccess: enabled })).toEqual([
        "settings:write",
      ]);
  });
});

describe("destructive cleanup settings", () => {
  it("keeps snapshots before removal on by default and requires complete stored custom project rules", () => {
    expect(decodeServerSettings({}).storageCleanup).toMatchObject({
      worktreeAfterDays: 7,
      worktreeKeepRecent: 15,
      worktreeSnapshotChanges: true,
      worktreeKeepWhen: "uncommitted-changes",
    });
    expect(
      decodeServerSettingsPatch({
        worktreeCleanup: { mode: "custom", rules: { worktreeAfterDays: 8 } },
      }),
    ).toEqual({ worktreeCleanup: { mode: "custom", rules: { worktreeAfterDays: 8 } } });
    expect(() =>
      decodeServerSettings({
        projectSettingsOverrides: {
          project: { worktreeCleanup: { mode: "custom", rules: { worktreeAfterDays: 8 } } },
        },
      }),
    ).toThrow();
    expect(() =>
      decodeServerSettingsPatch({ storageCleanup: { worktreeKeepWhen: "unknown" } }),
    ).toThrow();
  });
});

describe("settings migrations and wire compatibility", () => {
  it("keeps the legacy idleCompaction switch a boolean on the wire for shipped clients", () => {
    expect(globalIdleCompaction(decodeServerSettings({ compactIdleThreads: true }))).toBe(
      "beforeCacheExpires",
    );
    expect(globalIdleCompaction(decodeServerSettings({ compactIdleThreads: "off" }))).toBe("off");
    const encode = Schema.encodeSync(Schema.toCodecJson(ServerSettings));
    for (const mode of ["onReturn", "beforeCacheExpires", "off"] as const) {
      const encoded = encode(withIdleCompaction(DEFAULT_SERVER_SETTINGS, mode)) as {
        readonly compactIdleThreads: unknown;
        readonly idleCompaction: unknown;
      };
      expect(encoded.compactIdleThreads).toBe(mode === "beforeCacheExpires");
      expect(encoded.idleCompaction).toBe(mode);
    }
  });

  it.each([
    [true, "hold"],
    [false, "direct"],
  ] as const)("migrates legacy confirmQuit %s to %s", (legacyValue, mode) => {
    const settings = decodeClientSettings({ confirmQuit: legacyValue });
    expect(settings.confirmQuit).toBe(mode);
    expect(encodeClientSettings(settings).confirmQuit).toBe(mode);
  });

  it("normalizes legacy string sourceControlWritingStyle in snapshots only and rejects it in patches", () => {
    const input = { sourceControlWritingStyle: "  Prefer concise wording.  " };
    expect(decodeServerSettings(input).sourceControlWritingStyle).toEqual({
      mode: "custom",
      customInstructions: "Prefer concise wording.",
      followChangeRequestTemplates: true,
    });
    expect(() => decodeServerSettingsPatch(input)).toThrow();
  });

  it("keeps EAS hosts out of older SSH deviceHosts and rejects SSH option injection and ambiguous ids", () => {
    const decodeOlderDeviceHostSettings = Schema.decodeUnknownSync(
      Schema.Struct({
        deviceHosts: Schema.Array(Schema.Struct({ id: Schema.String, target: Schema.String })),
      }),
    );
    const settings = decodeServerSettings({
      deviceHosts: [{ id: "mini", label: "Mac mini", target: "user@mini" }],
      easDeviceHosts: [{ kind: "eas", id: "eas", label: "EAS Simulator" }],
    });
    expect(decodeOlderDeviceHostSettings(encodeServerSettings(settings)).deviceHosts).toEqual([
      { id: "mini", target: "user@mini" },
    ]);
    const host = { id: "mini", label: "Mac mini", target: "user@mini", port: 2222 };
    expect(() => decodeServerSettings({ deviceHosts: [host, host] })).toThrow();
    expect(() => decodeServerSettings({ deviceHosts: [{ ...host, id: "local" }] })).toThrow();
    expect(() =>
      decodeServerSettings({ deviceHosts: [{ ...host, target: "-oProxyCommand=bad" }] }),
    ).toThrow();
    expect(() => decodeServerSettings({ deviceHosts: [{ ...host, port: 0 }] })).toThrow();
  });
});
