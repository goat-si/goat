import { SETTINGS_ACCESS } from "./agentSurface/settingsAccess.ts";
import { MemoryHubSettings, MemoryHubSettingsUpdateInput } from "./memory.ts";
import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import { type CommandId, ProjectId } from "./baseSchemas.ts";
import { DEFAULT_OPENCODEX_BASE_URL } from "./codexRoute.ts";
import {
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderInstanceMutation,
} from "./providerInstance.ts";
import {
  ClientSettingsSchema,
  ClientSettingsPatch,
  ClaudeSettings,
  CodexSettings,
  ServerSettingsError,
  DEFAULT_SERVER_SETTINGS,
  PROJECT_SCOPED_SERVER_SETTING_KEYS,
  implicitDefaultInstance,
  isDevinAcpRegistryInstance,
  globalIdleCompaction,
  idleCompactionPatch,
  requiredScopesForProjectMutation,
  requiredScopesForServerSettingsPatch,
  resolveIdleCompaction,
  resolveProjectProviderInstanceEnabled,
  resolveProviderInstanceEnabled,
  ServerSettings,
  ServerSettingsPatch,
  withIdleCompaction,
} from "./settings.ts";
import { DEFAULT_SNOOZE_PRESETS, MAX_SNOOZE_PRESETS } from "./snoozePresets.ts";
const decodeClientSettings = Schema.decodeUnknownSync(ClientSettingsSchema);
const decodeClientSettingsPatch = Schema.decodeUnknownSync(ClientSettingsPatch);
const encodeClientSettings = Schema.encodeSync(ClientSettingsSchema);
const decodeServerSettings = Schema.decodeUnknownSync(ServerSettings);
const decodeServerSettingsPatch = Schema.decodeUnknownSync(ServerSettingsPatch);
const encodeServerSettings = Schema.encodeSync(ServerSettings);
const decodeClaudeSettings = Schema.decodeUnknownSync(ClaudeSettings);
const decodeMemoryHubSettings = Schema.decodeSync(MemoryHubSettings);
const decodeUnknownMemoryHubSettings = Schema.decodeUnknownSync(MemoryHubSettings);
const decodeMemoryHubSettingsUpdate = Schema.decodeSync(MemoryHubSettingsUpdateInput);

it("defaults the execution machine to last and accepts only machine choices on reads and patches", () => {
  expect(decodeServerSettings({}).defaultExecutionMachine).toBe("last");
  expect(decodeServerSettingsPatch({})).not.toHaveProperty("defaultExecutionMachine");
  for (const defaultExecutionMachine of ["last", "hub", "9", "desk.A_b-2", "a".repeat(256)]) {
    const input = { defaultExecutionMachine };
    expect(decodeServerSettings(input).defaultExecutionMachine).toBe(defaultExecutionMachine);
    expect(decodeServerSettingsPatch(input)).toEqual(input);
  }
  for (const defaultExecutionMachine of [null, false, "", "-node", "a/b", " hub", "a\n", "a".repeat(257)]) {
    const input = { defaultExecutionMachine };
    expect(() => decodeServerSettings(input)).toThrow();
    expect(() => decodeServerSettingsPatch(input)).toThrow();
  }
});

it("lets administrators disable agent theme publication", () => {
  expect(decodeServerSettings({}).enableAgentThemeWrites).toBe(false);
  expect(decodeServerSettingsPatch({ enableAgentThemeWrites: false })).toEqual({
    enableAgentThemeWrites: false,
  });
  expect(decodeServerSettings({ enableAgentThemeWrites: false }).enableAgentThemeWrites).toBe(
    false,
  );
});

it("moves work between accounts by default and keeps a person's off", () => {
  expect(decodeServerSettings({}).automaticAccountSwitching).toBe(true);
  expect(
    decodeServerSettings({ automaticAccountSwitching: false }).automaticAccountSwitching,
  ).toBe(false);
  expect(decodeServerSettingsPatch({})).not.toHaveProperty("automaticAccountSwitching");
  expect(decodeServerSettingsPatch({ automaticAccountSwitching: false })).toEqual({
    automaticAccountSwitching: false,
  });
});

it("defaults blocked browser hosts to empty and normalizes valid writes", () => {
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

it("defaults strict computer-use input guards off (opt-in), as the GOAT 2 host does", () => {
  // crates/goat2-contracts/src/settings.rs: a missing key decodes as guards off; true opts in.
  expect(decodeServerSettings({}).cuaStrictInputGuards).toBe(false);
  expect(decodeServerSettings({ cuaStrictInputGuards: true }).cuaStrictInputGuards).toBe(true);
});

it("keeps the Vault fence off until a person turns it on", () => {
  // crates/goat2-contracts/src/settings.rs: a missing key decodes as off.
  expect(decodeServerSettings({}).vaultFenceEnabled).toBe(false);
  for (const vaultFenceEnabled of [true, false]) {
    expect(decodeServerSettings({ vaultFenceEnabled }).vaultFenceEnabled).toBe(vaultFenceEnabled);
    expect(decodeServerSettingsPatch({ vaultFenceEnabled })).toEqual({ vaultFenceEnabled });
  }
  expect(decodeServerSettingsPatch({})).toEqual({});
  for (const invalid of [null, "true", 1]) {
    expect(() => decodeServerSettingsPatch({ vaultFenceEnabled: invalid })).toThrow();
  }
  expect(SETTINGS_ACCESS.vaultFenceEnabled.access).toBe("person");
});

it("leaves Google Workspace data unchecked in full access until a person turns the check on", () => {
  // crates/goat2-contracts/src/settings.rs: a missing key decodes as off.
  const key = "enforceWorkspaceTransferInFullAccess";
  expect(decodeServerSettings({})[key]).toBe(false);
  expect(decodeServerSettings({ [key]: true })[key]).toBe(true);
  expect(decodeServerSettingsPatch({ [key]: true })).toEqual({ [key]: true });
  for (const invalid of [null, "true", 1]) {
    expect(() => decodeServerSettingsPatch({ [key]: invalid })).toThrow();
  }
  // No agent path writes it, neither on nor off.
  expect(SETTINGS_ACCESS[key].access).toBe("person");
});

describe("Connect hub standing consent", () => {
  it("defaults off and preserves an explicit Boolean policy", () => {
    expect(decodeServerSettings({}).hub.connectDevicesHubProxy).toBe(false);
    expect(decodeServerSettings({ hub: { enabled: true } }).hub.connectDevicesHubProxy).toBe(false);
    for (const enabled of [false, true]) {
      const patch = { hub: { connectDevicesHubProxy: enabled } };
      expect(decodeServerSettingsPatch(patch)).toEqual(patch);
      expect(decodeServerSettings(patch).hub.connectDevicesHubProxy).toBe(enabled);
      expect(requiredScopesForServerSettingsPatch(decodeServerSettingsPatch(patch))).toEqual([
        "settings:write",
      ]);
    }
    for (const invalid of [null, "true"]) {
      expect(() =>
        decodeServerSettingsPatch({ hub: { connectDevicesHubProxy: invalid } }),
      ).toThrow();
    }
  });
});

describe("agent tool listing", () => {
  it("lists the core tools to an environment that never chose, and keeps full for one that did", () => {
    expect(decodeServerSettings({}).agentToolListing).toBe("core");
    expect(decodeServerSettings({ agentToolListing: "full" }).agentToolListing).toBe("full");
    expect(decodeServerSettingsPatch({ agentToolListing: "full" })).toEqual({
      agentToolListing: "full",
    });
  });
});

describe("storage cleanup settings", () => {
  it("turns worktree cleanup on by default, with snapshots before removal and no preview wait", () => {
    expect(decodeServerSettings({}).worktreeCleanup).toBeNull();
    expect(decodeServerSettings({}).storageCleanup).toMatchObject({
      worktreeAfterDays: 7,
      worktreeKeepRecent: 15,
      worktreeOnArchive: true,
      worktreeOnDelete: true,
      worktreeSnapshotChanges: true,
      worktreeSnapshotDays: 30,
      worktreeBuildOutputHours: 24,
      worktreeBuildOutputBudgetGib: 50,
      worktreeKeepWhen: "uncommitted-changes",
      worktreeCleanupPreview: false,
    });
  });

  it("keeps cloud machines joining a hub whose settings predate the switch", () => {
    expect(decodeServerSettings({ hub: { enabled: true } }).hub.autoJoinCloudMachines).toBe(true);
    expect(
      decodeServerSettings({ hub: { enabled: true, autoJoinCloudMachines: false } }).hub
        .autoJoinCloudMachines,
    ).toBe(false);
  });

  it("accepts partial custom patches but requires complete stored project rules", () => {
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
    expect(
      decodeServerSettings({
        projectSettingsOverrides: {
          project: {
            worktreeCleanup: {
              mode: "custom",
              rules: {
                worktreeAfterDays: null,
                worktreeOnMerge: false,
                worktreeOnDelete: false,
                worktreeUnchanged: false,
              },
            },
          },
        },
      }).projectSettingsOverrides[ProjectId.make("project")]?.worktreeCleanup,
    ).toMatchObject({
      mode: "custom",
      rules: { worktreeSettledAfterDays: null, worktreeKeepWhen: "uncommitted-changes" },
    });
  });

  it("decodes older custom rules with the default local-file policy", () => {
    const settings = decodeServerSettings({
      worktreeCleanup: {
        mode: "custom",
        rules: {
          worktreeAfterDays: 8,
          worktreeOnMerge: false,
          worktreeOnDelete: false,
          worktreeUnchanged: false,
        },
      },
    });
    expect(settings.worktreeCleanup).toMatchObject({
      rules: { worktreeKeepWhen: "uncommitted-changes" },
    });
    expect(
      decodeServerSettingsPatch({ storageCleanup: { worktreeKeepWhen: "tracked-changes" } }),
    ).toEqual({ storageCleanup: { worktreeKeepWhen: "tracked-changes" } });
    expect(() =>
      decodeServerSettingsPatch({ storageCleanup: { worktreeKeepWhen: "unknown" } }),
    ).toThrow();
  });
});

describe("usage history retention", () => {
  it("keeps the legacy default and round-trips configured retention", () => {
    expect(decodeServerSettings({}).usageHistoryRetentionDays).toBe(92);
    for (const days of [30, "unlimited"] as const) {
      const patch = decodeServerSettingsPatch({ usageHistoryRetentionDays: days });
      expect(patch.usageHistoryRetentionDays).toBe(days);
      const encoded = encodeServerSettings(decodeServerSettings(patch));
      expect(decodeServerSettings(encoded).usageHistoryRetentionDays).toBe(days);
    }
  });

  it.each([0, -1, 1.5, null, "forever"])("rejects invalid retention %s", (days) => {
    expect(() => decodeServerSettings({ usageHistoryRetentionDays: days })).toThrow();
    expect(() => decodeServerSettingsPatch({ usageHistoryRetentionDays: days })).toThrow();
  });
});

describe("custom model settings", () => {
  const capabilities = {
    optionDescriptors: [
      {
        id: "effort",
        label: "Reasoning",
        type: "select",
        options: [{ id: "high", label: "High", isDefault: true }],
      },
    ],
  };

  it("accepts legacy bare slugs alongside full entries", () => {
    const decoded = decodeClaudeSettings({
      customModels: ["bare-slug", { slug: "named", name: "Named", capabilities }],
    });
    expect(decoded.customModels).toEqual([
      "bare-slug",
      { slug: "named", name: "Named", capabilities },
    ]);
  });
});

describe("resolveIdleCompaction", () => {
  it("lets a Claude instance override the global default", () => {
    const settings = decodeServerSettings({
      idleCompaction: "off",
      providerInstances: {
        claude_work: { driver: "claudeAgent", config: { idleCompaction: "onReturn" } },
        claude_personal: { driver: "claudeAgent" },
      },
    });
    expect(resolveIdleCompaction(settings, ProviderInstanceId.make("claude_work"))).toBe(
      "onReturn",
    );
    expect(resolveIdleCompaction(settings, ProviderInstanceId.make("claude_personal"))).toBe("off");
    expect(resolveIdleCompaction(settings, ProviderInstanceId.make("claudeAgent"))).toBe("off");
  });

  it("reads the mode from the legacy switch, in either form servers saved it", () => {
    expect(globalIdleCompaction(decodeServerSettings({ compactIdleThreads: true }))).toBe(
      "beforeCacheExpires",
    );
    expect(globalIdleCompaction(decodeServerSettings({ compactIdleThreads: "off" }))).toBe("off");
    expect(globalIdleCompaction(decodeServerSettings({}))).toBe("onReturn");
  });

  it("keeps the legacy switch a boolean, as shipped clients decode it", () => {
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

  it("patches the field the server reads", () => {
    expect(
      idleCompactionPatch({ compactIdleThreads: false, idleCompaction: "onReturn" }, "off"),
    ).toEqual({
      idleCompaction: "off",
    });
    expect(idleCompactionPatch({ compactIdleThreads: "onReturn" }, "off")).toEqual({
      compactIdleThreads: "off",
    });
    expect(idleCompactionPatch({ compactIdleThreads: false }, "beforeCacheExpires")).toEqual({
      compactIdleThreads: true,
    });
  });
});

describe("ClientSettings notifications", () => {
  it("shows every thread of a sidebar section until a limit from 1 to 15 is picked", () => {
    const limit = (value: unknown) =>
      decodeClientSettingsPatch({ sidebarSectionThreadPreviewCount: value })
        .sidebarSectionThreadPreviewCount;
    expect(decodeClientSettings({}).sidebarSectionThreadPreviewCount).toBeNull();
    expect([null, 1, 15].map(limit)).toEqual([null, 1, 15]);
    for (const invalid of [0, 16, 2.5, "all"]) expect(() => limit(invalid)).toThrow();
  });

  it("defaults old settings to status and rejects unknown screen reader levels", () => {
    expect(decodeClientSettings({}).screenReaderAnnouncements).toBe("status");
    expect(
      decodeClientSettingsPatch({ screenReaderAnnouncements: "everything" })
        .screenReaderAnnouncements,
    ).toBe("everything");
    expect(() => decodeClientSettingsPatch({ screenReaderAnnouncements: "unknown" })).toThrow();
  });
  it("requires opt-in when existing settings omit notification preferences", () => {
    expect(decodeClientSettings({}).notificationMode).toBe("off");
    expect(decodeClientSettings({}).inAppNotificationsEnabled).toBe(false);
    expect(decodeClientSettingsPatch({})).not.toHaveProperty("inAppNotificationsEnabled");
    expect(decodeClientSettingsPatch({})).not.toHaveProperty("notificationMode");
  });
});

describe("ClientSettings appearance", () => {
  it("defaults the appearance style and backdrop for new and older settings", () => {
    for (const payload of [{}, { glassOpacity: 60 }]) {
      const settings = decodeClientSettings(payload);
      expect(settings.appearancePreset).toBe("default");
      expect(settings.glassBackdrop).toBe("built-in");
      expect(settings.glassOpacity).toBe("glassOpacity" in payload ? 60 : 80);
    }
  });

  it("accepts Liquid Glass style patches and rejects unknown styles", () => {
    expect(decodeClientSettingsPatch({ appearancePreset: "liquid-glass" })).toEqual({
      appearancePreset: "liquid-glass",
    });
    expect(() => decodeClientSettingsPatch({ appearancePreset: "frosted" })).toThrow();
  });
});

describe("ClientSettings quit confirmation", () => {
  it.each([
    [true, "hold"],
    [false, "direct"],
  ] as const)("migrates the legacy %s value to %s", (legacyValue, mode) => {
    const settings = decodeClientSettings({ confirmQuit: legacyValue });

    expect(settings.confirmQuit).toBe(mode);
    expect(encodeClientSettings(settings).confirmQuit).toBe(mode);
  });
});

describe("ClientSettings environment identification", () => {
  it("defaults to pill and accepts each presentation mode", () => {
    expect(decodeClientSettings({}).environmentIdentificationMode).toBe("pill");

    for (const mode of ["artwork", "pill", "none"] as const) {
      expect(
        decodeClientSettingsPatch({ environmentIdentificationMode: mode })
          .environmentIdentificationMode,
      ).toBe(mode);
    }
  });
});

describe("ClientSettings sidebar", () => {
  it("defaults to Activity view", () => {
    expect(decodeClientSettings({}).projectsSidebarEnabled).toBe(false);
  });

  it("moves clients that only saved the old Projects default to Activity view", () => {
    const decoded = decodeClientSettings({ legacySidebarEnabled: true });
    expect(decoded.projectsSidebarEnabled).toBe(false);
    expect(decoded).not.toHaveProperty("legacySidebarEnabled");
  });

  it("drops the retired sidebar v2 beta keys, resetting everyone to the default", () => {
    const decoded = decodeClientSettings({
      sidebarV2Enabled: false,
      sidebarV2ConfiguredByUser: true,
    });
    expect(decoded.projectsSidebarEnabled).toBe(false);
    expect(decoded).not.toHaveProperty("sidebarV2Enabled");
    expect(decoded).not.toHaveProperty("sidebarV2ConfiguredByUser");
  });

  it.each([true, false])("preserves an explicit sidebar view choice: %s", (value) => {
    expect(decodeClientSettings({ projectsSidebarEnabled: value }).projectsSidebarEnabled).toBe(
      value,
    );
    expect(
      decodeClientSettingsPatch({ projectsSidebarEnabled: value }).projectsSidebarEnabled,
    ).toBe(value);
  });
});

describe("ClientSettings context window meter", () => {
  it("shows by default, even for settings persisted with the old default-off flag", () => {
    expect(decodeClientSettings({}).contextWindowMeterHidden).toBe(false);
    expect(
      decodeClientSettings({ contextWindowMeterEnabled: false }).contextWindowMeterHidden,
    ).toBe(false);
  });

  it("preserves an explicit opt-out", () => {
    expect(decodeClientSettings({ contextWindowMeterHidden: true }).contextWindowMeterHidden).toBe(
      true,
    );
    expect(
      decodeClientSettingsPatch({ contextWindowMeterHidden: true }).contextWindowMeterHidden,
    ).toBe(true);
  });
});

describe("provider enabled defaults", () => {
  it("resolves instance enabled state with explicit false winning", () => {
    const grok = ProviderDriverKind.make("grok");
    const codex = ProviderDriverKind.make("codex");
    expect(resolveProviderInstanceEnabled({ driver: grok, config: {} })).toBe(false);
    expect(resolveProviderInstanceEnabled({ driver: codex, config: {} })).toBe(true);
    expect(
      resolveProviderInstanceEnabled({ driver: ProviderDriverKind.make("ollama"), config: {} }),
    ).toBe(true);
    expect(resolveProviderInstanceEnabled({ driver: grok, enabled: true, config: {} })).toBe(true);
    expect(resolveProviderInstanceEnabled({ driver: codex, enabled: false, config: {} })).toBe(
      false,
    );
    expect(resolveProviderInstanceEnabled({ driver: grok, config: { enabled: true } })).toBe(true);
    expect(
      resolveProviderInstanceEnabled({ driver: grok, enabled: true, config: { enabled: false } }),
    ).toBe(false);
    expect(
      resolveProviderInstanceEnabled({ driver: codex, enabled: false, config: { enabled: true } }),
    ).toBe(false);
  });
});

describe("ServerSettings worktree defaults", () => {
  it("decodes settings saved before snooze options with today's snooze choices", () => {
    expect(decodeServerSettings({}).snoozePresets).toEqual([
      { kind: "after", minutes: 60 },
      { kind: "after", minutes: 180 },
      { kind: "at", day: "today", time: "18:00" },
      { kind: "at", day: "tomorrow", time: "09:00" },
      { kind: "at", day: "monday", time: "09:00" },
    ]);
    expect(DEFAULT_SERVER_SETTINGS.snoozePresets).toEqual(DEFAULT_SNOOZE_PRESETS);
    expect(decodeServerSettings({ snoozePresets: [] }).snoozePresets).toEqual([]);
  });

  it("rejects snooze options the menu cannot resolve", () => {
    expect(() =>
      decodeServerSettingsPatch({ snoozePresets: [{ kind: "at", day: "today", time: "24:00" }] }),
    ).toThrow();
    expect(() =>
      decodeServerSettingsPatch({ snoozePresets: [{ kind: "after", minutes: 0 }] }),
    ).toThrow();
    expect(() =>
      decodeServerSettingsPatch({
        snoozePresets: Array.from({ length: MAX_SNOOZE_PRESETS + 1 }, (_, index) => ({
          kind: "after",
          minutes: index + 1,
        })),
      }),
    ).toThrow();
  });

  it("defaults the thread env mode to inherit and keeps stored values", () => {
    expect(decodeServerSettings({}).defaultThreadEnvMode).toBeNull();
    expect(decodeServerSettings({ defaultThreadEnvMode: "worktree" }).defaultThreadEnvMode).toBe(
      "worktree",
    );
    expect(
      decodeServerSettings({ defaultThreadEnvMode: "remote" }).defaultThreadEnvMode,
    ).toBeNull();
    expect(
      decodeServerSettingsPatch({ defaultThreadEnvMode: null }).defaultThreadEnvMode,
    ).toBeNull();
  });

  it("keeps an inherited thread env mode off the wire for older clients", () => {
    const encode = Schema.encodeSync(ServerSettings);
    expect("defaultThreadEnvMode" in encode(decodeServerSettings({}))).toBe(false);
    expect(
      encode(decodeServerSettings({ defaultThreadEnvMode: "worktree" })).defaultThreadEnvMode,
    ).toBe("worktree");
  });
});

describe("ServerSettings.sourceControlWritingStyle", () => {
  it.each([
    { legacy: "", mode: "repo_conventions", customInstructions: "" },
    { legacy: " \t\n ", mode: "repo_conventions", customInstructions: "" },
    {
      legacy: "  Prefer concise wording.\nKeep issue references.  ",
      mode: "custom",
      customInstructions: "Prefer concise wording.\nKeep issue references.",
    },
  ])("normalizes legacy writing style $legacy in snapshots only", ({ legacy, ...expected }) => {
    const style = { ...expected, followChangeRequestTemplates: true };
    for (const [input, normalized] of [
      [{ sourceControlWritingStyle: legacy }, { sourceControlWritingStyle: style }],
      [
        { projectSettingsOverrides: { project: { sourceControlWritingStyle: legacy } } },
        { projectSettingsOverrides: { project: { sourceControlWritingStyle: style } } },
      ],
    ] as const) {
      const settings = decodeServerSettings(input);
      expect(settings).toMatchObject(normalized);
      expect(encodeServerSettings(settings)).toMatchObject(normalized);
      expect(() => decodeServerSettingsPatch(input)).toThrow();
    }
  });
});

describe("ServerSettings environment icon", () => {
  it("decodes a kind from a newer server as null instead of failing the snapshot", () => {
    expect(decodeServerSettings({ environmentIcon: "toaster" }).environmentIcon).toBeNull();
  });
});

const decodeDeviceHostSettings = Schema.decodeSync(ServerSettings);

// `deviceHosts` as it was decoded before EAS hosts existed: an SSH host needs a target.
const decodeOlderDeviceHostSettings = Schema.decodeUnknownSync(
  Schema.Struct({
    deviceHosts: Schema.Array(Schema.Struct({ id: Schema.String, target: Schema.String })),
  }),
);

it("keeps EAS hosts out of the SSH host list servers and clients before EAS hosts decode", () => {
  const settings = decodeDeviceHostSettings({
    deviceHosts: [{ id: "mini", label: "Mac mini", target: "user@mini" }],
    easDeviceHosts: [{ kind: "eas", id: "eas", label: "EAS Simulator" }],
  });
  const wire = encodeServerSettings(settings);
  expect(decodeOlderDeviceHostSettings(wire).deviceHosts).toEqual([
    { id: "mini", target: "user@mini" },
  ]);
  expect(settings.easDeviceHosts.map((host) => host.id)).toEqual(["eas"]);
});

it("validates remote device hosts and rejects ambiguous host ids", () => {
  const host = { id: "mini", label: "Mac mini", target: "user@mini", port: 2222 };
  // Hosts saved before EAS hosts existed have no `kind`; they are SSH hosts.
  expect(decodeDeviceHostSettings({ deviceHosts: [host] }).deviceHosts).toEqual([
    { kind: "ssh", ...host },
  ]);
  expect(() => decodeDeviceHostSettings({ deviceHosts: [host, host] })).toThrow();
  expect(() => decodeDeviceHostSettings({ deviceHosts: [{ ...host, id: "local" }] })).toThrow();
  expect(() =>
    decodeDeviceHostSettings({ deviceHosts: [{ ...host, target: "-oProxyCommand=bad" }] }),
  ).toThrow();
  expect(() => decodeDeviceHostSettings({ deviceHosts: [{ ...host, port: 0 }] })).toThrow();
});

describe("branch naming settings", () => {
  it("defaults missing settings to the GOAT static prefix", () => {
    expect(decodeServerSettings({})).toMatchObject({
      branchNamingMode: "static",
      branchNamePrefix: "goat",
      branchNameInstructions: "",
    });
  });
  it("preserves an explicitly saved legacy prefix", () => {
    expect(decodeServerSettings({ branchNamePrefix: "t3" }).branchNamePrefix).toBe("t3"); // goat-rename: legacy
  });
});

describe("resolveProjectProviderInstanceEnabled", () => {
  const projectId = "project-a" as ProjectId;
  const instanceId = ProviderInstanceId.make("codex_work");

  it("lets a project disable an instance the machine enabled", () => {
    const settings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [instanceId]: { driver: ProviderDriverKind.make("codex"), enabled: true },
      },
      projectSettingsOverrides: {
        [projectId]: { providerInstances: { [instanceId]: { enabled: false } } },
      },
    };
    expect(resolveProjectProviderInstanceEnabled(settings, projectId, instanceId)).toBe(false);
  });
});

describe("implicitDefaultInstance", () => {
  const claudeAgent = ProviderInstanceId.make("claudeAgent");
  const claudeCloud = ProviderInstanceId.make("claudeCloud");
  const cloudDriver = ProviderDriverKind.make("claudeCloud");

  it("requires explicit enablement for fx in existing settings", () => {
    const fx = ProviderInstanceId.make("fx");
    const driver = ProviderDriverKind.make("fx");
    const settings = { ...DEFAULT_SERVER_SETTINGS, providerInstances: {} };
    expect(implicitDefaultInstance(settings, driver).enabled).toBe(false);
    expect(resolveProjectProviderInstanceEnabled(settings, null, fx)).toBe(false);
    expect(
      resolveProjectProviderInstanceEnabled(
        { ...settings, providerInstances: { [fx]: { driver, enabled: true } } },
        null,
        fx,
      ),
    ).toBe(true);
  });

  it("follows the effective sibling state and project resolution", () => {
    const off = { ...DEFAULT_SERVER_SETTINGS, providerInstances: { [claudeAgent]: { driver: ProviderDriverKind.make("claudeAgent"), enabled: false } } };
    expect(implicitDefaultInstance(off, cloudDriver)).toEqual({ present: true, enabled: false });
    expect(resolveProjectProviderInstanceEnabled(off, null, claudeCloud)).toBe(false);

    const on = {
      ...off,
      providerInstances: { [claudeAgent]: { driver: ProviderDriverKind.make("claudeAgent"), enabled: true } },
    };
    expect(implicitDefaultInstance(on, cloudDriver)).toEqual({ present: true, enabled: true });
    expect(resolveProjectProviderInstanceEnabled(on, null, claudeCloud)).toBe(true);
  });

  it("suppresses the implicit cloud slot for a custom-id cloud instance", () => {
    const settings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [ProviderInstanceId.make("claude_cloud_work")]: { driver: cloudDriver, enabled: true },
        [claudeAgent]: { driver: ProviderDriverKind.make("claudeAgent"), enabled: false },
      },
    };
    expect(implicitDefaultInstance(settings, cloudDriver)).toEqual({
      present: false,
      enabled: false,
    });
    expect(resolveProjectProviderInstanceEnabled(settings, null, claudeCloud)).toBe(false);
  });

  it("honors an explicit default-id disable ahead of sibling enablement", () => {
    const settings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [claudeAgent]: { driver: ProviderDriverKind.make("claudeAgent"), enabled: true },
        [claudeCloud]: { driver: cloudDriver, enabled: false },
      },
    };
    expect(implicitDefaultInstance(settings, cloudDriver).present).toBe(false);
    expect(resolveProjectProviderInstanceEnabled(settings, null, claudeCloud)).toBe(false);
  });

  it("enables Devin Cloud only for an enabled Devin ACP instance", () => {
    const driver = ProviderDriverKind.make("devinCloud");
    const acp = ProviderDriverKind.make("acpRegistry");
    const settings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [ProviderInstanceId.make("devin")]: {
          driver: acp,
          enabled: true,
          config: { agentId: "devin" },
        },
      },
    };
    expect(implicitDefaultInstance(settings, driver)).toEqual({ present: true, enabled: true });
    expect(
      implicitDefaultInstance(
        {
          ...settings,
          providerInstances: {
            ...settings.providerInstances,
            [ProviderInstanceId.make("devin")]: {
              driver: acp,
              enabled: false,
              config: { agentId: "devin" },
            },
          },
        },
        driver,
      ).enabled,
    ).toBe(false);
  });

  it("treats a local devin command as a Devin ACP instance", () => {
    const acp = ProviderDriverKind.make("acpRegistry");
    expect(
      isDevinAcpRegistryInstance({
        driver: acp,
        config: { source: "local", commandPath: "/opt/bin/devin" },
      }),
    ).toBe(true);
    expect(
      isDevinAcpRegistryInstance({
        driver: acp,
        config: { source: "local", commandPath: "/bin/sh" },
      }),
    ).toBe(false);
    expect(
      isDevinAcpRegistryInstance({ driver: acp, config: { agentId: "devin", enabled: false } }),
    ).toBe(false);
  });

  it("ignores a project override for a cloud slot that does not run", () => {
    const projectId = "project-1" as ProjectId;
    const settings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [claudeAgent]: { driver: ProviderDriverKind.make("claudeAgent"), enabled: true },
        [ProviderInstanceId.make("claude_cloud_work")]: { driver: cloudDriver, enabled: true },
      },
      projectSettingsOverrides: {
        [projectId]: { providerInstances: { [claudeCloud]: { enabled: true } } },
      },
    };
    expect(resolveProjectProviderInstanceEnabled(settings, projectId, claudeCloud)).toBe(false);
  });
});

describe("requiredScopesForProjectMutation", () => {
  it("adds the settings scope only when a mutation carries scripts", () => {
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
});

describe("server model preferences", () => {
  it("distinguishes unmigrated lists from deliberately cleared lists", () => {
    expect(decodeServerSettings({})).toMatchObject({
      favorites: null,
      providerModelPreferences: null,
    });
    const input = { favorites: [], providerModelPreferences: {} };
    expect(encodeServerSettings(decodeServerSettings(input))).toMatchObject(input);
    expect(decodeServerSettingsPatch(input)).toEqual(input);
  });
});

describe("memory hub settings", () => {
  it("defaults old settings to disabled memory hub", () => {
    expect(decodeServerSettings({}).memoryHub).toEqual({ mode: "disabled" });
    expect(decodeServerSettings({}).memoryHubVersion).toBe(0);
  });
  it("round-trips hub and member without secret bytes", () => {
    for (const memoryHub of [
      { mode: "hub", memorySpaceId: null },
      {
        mode: "member",
        hubEnvironmentId: "env",
        endpoint: "https://hub.invalid",
        secretName: "memory-hub-member",
        memorySpaceId: null,
      },
    ])
      expect(encodeServerSettings(decodeServerSettings({ memoryHub }))).toMatchObject({
        memoryHub,
      });
  });
  it("rejects credentials query and nonloopback plain HTTP in hub endpoint", () => {
    for (const endpoint of [
      "https://user:pass@hub.invalid",
      "https://hub.invalid?x=y",
      "http://hub.invalid",
      "https://hub.invalid/path",
      "https://hub.invalid#secret",
    ])
      expect(() =>
        decodeMemoryHubSettings({
          mode: "member",
          hubEnvironmentId: "env",
          endpoint,
          secretName: "memory-hub-member",
          memorySpaceId: null,
        }),
      ).toThrow();
  });
  it("replaces memory hub configuration as one dedicated admin field", () => {
    expect(
      decodeMemoryHubSettingsUpdate({
        requestId: "00000000-0000-4000-8000-000000000001",
        expectedVersion: 0,
        action: "configure",
        settings: { mode: "disabled" },
      }),
    ).toMatchObject({ settings: { mode: "disabled" } });
    expect(() =>
      decodeUnknownMemoryHubSettings({
        mode: "disabled",
        endpoint: "https://old.invalid",
      }),
    ).toThrow();
  });
  it("rejects reserved memoryHub in generic settings patch", () => {
    for (const raw of [
      { memoryHub: { mode: "disabled" } },
      { memoryHubVersion: 1 },
      { standingInstructions: "valid", memoryHub: { mode: "disabled" } },
      { standingInstructions: "valid", memoryHubVersion: 1 },
    ])
      expect(() => decodeServerSettingsPatch(raw)).toThrow();
    expect(decodeServerSettingsPatch({ standingInstructions: "valid", futureField: 1 })).toEqual({
      standingInstructions: "valid",
    });
  });
});

describe("managed memory settings", () => {
  it("defaults installed agent memory on and owner source reads to an empty policy", () => {
    const settings = decodeServerSettings({});
    expect(settings.enableAgentMemoryAccess).toBe(true);
    expect(settings.memoryOwnerSourceReadPolicy).toEqual({
      allowedRequesterEnvironmentIds: [],
      ownerPolicyEpoch: 0,
      removals: [],
      enrollments: [],
    });
    expect(settings.memoryOwnerSourceReadPolicyVersion).toBe(0);
    expect(decodeServerSettings(encodeServerSettings(settings))).toEqual(settings);
  });
  it("round-trips memory off and guards both on/off updates with settings write", () => {
    expect(decodeServerSettings({ enableAgentMemoryAccess: false }).enableAgentMemoryAccess).toBe(
      false,
    );
    expect(decodeServerSettingsPatch({ enableAgentMemoryAccess: false })).toEqual({
      enableAgentMemoryAccess: false,
    });
    for (const enabled of [true, false])
      expect(requiredScopesForServerSettingsPatch({ enableAgentMemoryAccess: enabled })).toEqual([
        "settings:write",
      ]);
    expect(() => decodeServerSettingsPatch({ enableAgentMemoryAccess: "on" })).toThrow();
    for (const key of ["memoryOwnerSourceReadPolicy", "memoryOwnerSourceReadPolicyVersion"])
      expect(() =>
        decodeServerSettingsPatch({ [key]: key.endsWith("Version") ? 0 : {} }),
      ).toThrow();
  });
});

it("keeps process-neutral memory disabled and reserves automatic provenance from settings patches", () => {
  const decoded = decodeServerSettings({});
  expect(decoded.memoryHub).toEqual({ mode: "disabled" });
  expect(decoded).not.toHaveProperty("memoryHubProvenance");
  expect(() => decodeServerSettingsPatch({ memoryHubProvenance: null })).toThrow();
});

const decodeCodexSettings = Schema.decodeUnknownSync(CodexSettings);
const mutationCodec = Schema.toCodecJson(ProviderInstanceMutation);
const decodeInstanceMutation = Schema.decodeUnknownSync(mutationCodec);
const encodeInstanceMutation = Schema.encodeSync(mutationCodec);
const settingsErrorCodec = Schema.toCodecJson(ServerSettingsError);
const decodeSettingsError = Schema.decodeUnknownSync(settingsErrorCodec);
const encodeSettingsError = Schema.encodeSync(settingsErrorCodec);

describe("OpenCodex Home routing", () => {
  it("decodes legacy Codex settings as default", () => {
    expect(decodeCodexSettings({ launchArgs: "--enable feature" })).toMatchObject({
      modelRoute: "default",
      opencodexBaseUrl: DEFAULT_OPENCODEX_BASE_URL,
      opencodexAuth: "openai",
      launchArgs: "--enable feature",
    });
    expect(decodeCodexSettings({ opencodexBaseUrl: "  " }).opencodexBaseUrl).toBe("");
  });

  it.each([
    ["default", "openai"],
    ["opencodex", "openai"],
    ["opencodex", "none"],
  ])(
    "round-trips the Codex route and Home authentication through an instance mutation (%s, %s)",
    (modelRoute, opencodexAuth) => {
      const config = decodeCodexSettings({
        setupMode: "existing",
        modelRoute,
        opencodexAuth,
        opencodexBaseUrl: "http://127.0.0.1:10101/v1",
        launchArgs: "--enable feature",
      });
      const mutation = decodeInstanceMutation({
        operation: "upsert",
        instanceId: "codex_home",
        instance: { driver: "codex", displayName: "Codex · OpenCodex Home", config },
      });
      const restored = decodeInstanceMutation(
        JSON.parse(JSON.stringify(encodeInstanceMutation(mutation))),
      );
      expect(restored).toEqual(mutation);
      if (restored.operation === "remove") throw new Error("Expected an upsert mutation.");
      expect(decodeCodexSettings(restored.instance.config)).toEqual(config);
    },
  );

  it("rejects an unknown Codex model route or Home authentication", () => {
    expect(() => decodeCodexSettings({ modelRoute: "direct" })).toThrow();
    expect(() => decodeCodexSettings({ opencodexAuth: "authless" })).toThrow();
  });

  it("round-trips provider_instance_busy errors", () => {
    const error = new ServerSettingsError({
      settingsPath: "/sandbox/settings.json",
      operation: "write-file",
      providerInstanceId: "codex_home",
      code: "provider_instance_busy",
    });
    const restored = decodeSettingsError(JSON.parse(JSON.stringify(encodeSettingsError(error))));
    expect(restored.code).toBe("provider_instance_busy");
    expect(restored.providerInstanceId).toBe("codex_home");
    expect(restored.message).toBe(
      "End this instance's active sessions before changing its model route.",
    );
  });

  it("preserves legacy settings errors without a code", () => {
    const restored = decodeSettingsError({
      _tag: "ServerSettingsError",
      settingsPath: "/sandbox/settings.json",
      operation: "write-file",
    });
    expect(restored.code).toBeUndefined();
    expect(restored.message).toBe("Server settings write-file failed at /sandbox/settings.json.");
  });
});

describe("automatic server updates", () => {
  it("defaults existing settings to enabled", () => {
    expect(decodeServerSettings({}).automaticServerUpdates).toBe(true);
    expect(DEFAULT_SERVER_SETTINGS.automaticServerUpdates).toBe(true);
  });

  it.each([true, false])("round-trips %s in environment patches", (automaticServerUpdates) => {
    const input = { automaticServerUpdates };
    expect(encodeServerSettings(decodeServerSettings(input))).toMatchObject(input);
    expect(decodeServerSettingsPatch(input)).toEqual(input);
    expect(requiredScopesForServerSettingsPatch(input)).toContain("settings:write");
  });

  // The scheduler reads one environment value; a project override would show but do nothing.
  it("cannot be overridden per project", () => {
    expect(PROJECT_SCOPED_SERVER_SETTING_KEYS).not.toContain("automaticServerUpdates");
    const decoded = decodeServerSettings({
      projectSettingsOverrides: { project: { automaticServerUpdates: false } },
    });
    expect(decoded.projectSettingsOverrides[ProjectId.make("project")]).not.toHaveProperty(
      "automaticServerUpdates",
    );
  });

  it.each(["false", null, 0])("rejects a non-boolean value %s", (automaticServerUpdates) => {
    expect(() => decodeServerSettings({ automaticServerUpdates })).toThrow();
    expect(() => decodeServerSettingsPatch({ automaticServerUpdates })).toThrow();
  });
});

describe("channel automatic placement settings", () => {
  it("requires an explicit opt-in and uses normal settings write permission", () => {
    expect(decodeServerSettings({}).channelAutoPlacement).toBe(false);
    const patch = decodeServerSettingsPatch({ channelAutoPlacement: true });
    expect(patch.channelAutoPlacement).toBe(true);
    expect(requiredScopesForServerSettingsPatch(patch)).toContain("settings:write");
    expect(
      decodeServerSettings(encodeServerSettings(decodeServerSettings(patch))).channelAutoPlacement,
    ).toBe(true);
    expect(decodeServerSettingsPatch({ channelAutoPlacement: false }).channelAutoPlacement).toBe(
      false,
    );
  });
});

describe("host checkpoint replication settings", () => {
  it("keeps omission distinct from on and off and preserves host placement fields", () => {
    expect(decodeServerSettings({}).fleet.hosts).toBeUndefined();
    const fleet = {
      hosts: { box: { maxThreads: 4, allowGoals: false, checkpointReplication: "off" } },
    };
    expect(
      decodeServerSettings(encodeServerSettings(decodeServerSettings({ fleet }))).fleet,
    ).toEqual(fleet);
    expect(decodeServerSettingsPatch({ fleet })).toEqual({ fleet });
    expect(() =>
      decodeServerSettings({ fleet: { hosts: { box: { checkpointReplication: "automatic" } } } }),
    ).toThrow();
  });
});

describe("destination rail client settings", () => {
  it("decodes settings saved before the rail was customizable", () => {
    expect(decodeClientSettings({}).destinationRail).toEqual({ order: [], shown: [], hidden: [] });
  });

  it("keeps ids this version does not know", () => {
    const saved = { order: ["future-item", "notes"], shown: ["future-item"], hidden: ["bot"] };
    const settings = decodeClientSettings({ destinationRail: saved });
    expect(settings.destinationRail).toEqual(saved);
    expect(encodeClientSettings(settings).destinationRail).toEqual(saved);
  });
});

it("validates the per-agent memory limit setting", () => {
  expect(decodeServerSettings({}).agentMemoryLimitGiB).toBeNull();
  expect(decodeServerSettingsPatch({ agentMemoryLimitGiB: 0 }).agentMemoryLimitGiB).toBe(0);
  expect(decodeServerSettingsPatch({ agentMemoryLimitGiB: 1024 }).agentMemoryLimitGiB).toBe(1024);
  expect(() => decodeServerSettingsPatch({ agentMemoryLimitGiB: -1 })).toThrow();
  expect(() => decodeServerSettingsPatch({ agentMemoryLimitGiB: 1025 })).toThrow();
  expect(() => decodeServerSettingsPatch({ agentMemoryLimitGiB: 1.5 })).toThrow();
});

it("defaults Codex survival and validates its patch", () => {
  expect(decodeServerSettings({}).codexTurnsSurviveServerStop).toBe("restart");
  for (const value of ["off", "restart", "always"]) {
    expect(decodeServerSettingsPatch({ codexTurnsSurviveServerStop: value })).toEqual({
      codexTurnsSurviveServerStop: value,
    });
  }
  expect(() => decodeServerSettingsPatch({ codexTurnsSurviveServerStop: "invalid" })).toThrow();
});
