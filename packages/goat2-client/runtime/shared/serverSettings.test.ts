import {
  DEFAULT_SERVER_SETTINGS as defaults, EnvironmentId, PROJECT_SETTINGS_OVERRIDES_REMOVAL,
  ProjectId, ProviderDriverKind, ProviderInstanceId, SecretProviderId, SecretProviderKind,
  ServerSettings, ServerSettingsPatch, UsageLimitSourceId, resolveProjectBuiltInSkillEnabled,
} from "@goat2/contracts";
import { minutes, seconds, toMillis } from "effect/Duration";
import { decodeSync } from "effect/Schema";
import { describe, expect, it } from "vitest";
import { resolveServerBackgroundActivitySettings } from "./backgroundActivitySettings.ts";
import { createModelSelection } from "@goat2/client/runtime/shared/model";
import { applyServerSettingsPatch as patch, resolveModelPreferences } from "./serverSettings.ts";
import { fallbackTextGenerationModelSelection } from "./serverSettingsTextGeneration.ts";

const fromDefaults = (changes: ServerSettingsPatch) => patch(defaults, changes);
const github = (fields: Record<string, unknown>) => ({ sourceControlHosts: { github: fields } });
const codex = ProviderInstanceId.make("codex");
const work = ProviderInstanceId.make("codex_work");
const driver = ProviderDriverKind.make("codex");
const projectA = ProjectId.make("project-a");
const projectB = ProjectId.make("project-b");
const disabledProvider = () => ({ [work]: { enabled: false } });
type ProjectEntry = NonNullable<ServerSettingsPatch["projectSettingsOverrides"]>[ProjectId];
const projectPatch = (entry: ProjectEntry) => ({ projectSettingsOverrides: { [projectA]: entry } });

describe("fallbackTextGenerationModelSelection", () => {
  it("falls back to a configured non-default instance", () => {
    const instances = { [work]: { driver, config: {} } };
    expect(fallbackTextGenerationModelSelection(instances, (id) => id === work)?.instanceId).toBe(work);
  });
});

it("uses Big Pickle when only OpenCode is enabled", () => {
  expect(fallbackTextGenerationModelSelection({}, (id) => id === "opencode")).toEqual({
    instanceId: "opencode", model: "opencode/big-pickle",
  });
});

describe("serverSettings helpers", () => {
  it("keeps the execution machine across unrelated edits and resets it to last", () => {
    const pinned = fromDefaults({ defaultExecutionMachine: "desk" });
    const changed = patch(pinned, { promptSuggestions: false });
    expect(changed.defaultExecutionMachine).toBe("desk");
    const reset = patch(changed, { defaultExecutionMachine: "last" });
    expect(reset.defaultExecutionMachine).toBe(defaults.defaultExecutionMachine);
  });
  it("keeps the cloud auto-join switch off when another hub setting changes", () => {
    const off = fromDefaults({ hub: { autoJoinCloudMachines: false } });
    expect(patch(off, { hub: { cloudHolder: "auto" } }).hub).toMatchObject({
      cloudHolder: "auto", autoJoinCloudMachines: false,
    });
  });
  it("keeps the larger GOAT Bot home claim whatever order writes arrive in", () => {
    const claim = (id: string, claimedAt: number, claimId: string) => ({
      goatBotHome: { environmentId: EnvironmentId.make(id), claimedAt, claimId },
    });
    const older = claim("mac", 1_000, "b");
    const newer = claim("mini", 2_000, "a");
    const sameTimeLarger = claim("suji", 2_000, "c");
    const forward = patch(fromDefaults(older), newer);
    const reversed = patch(fromDefaults(newer), older);
    expect(forward.goatBotHome).toEqual(newer.goatBotHome);
    expect(reversed.goatBotHome).toEqual(newer.goatBotHome);
    expect(patch(forward, sameTimeLarger).goatBotHome).toEqual(sameTimeLarger.goatBotHome);
    expect(patch(fromDefaults(sameTimeLarger), newer).goatBotHome).toEqual(sameTimeLarger.goatBotHome);
    expect(patch(forward, { sidebarAutoSettleOnMerge: true }).goatBotHome).toEqual(newer.goatBotHome);
  });
  it("translates a shipped client's idle compaction switch into a mode", () => {
    const off = fromDefaults({ idleCompaction: "off" });
    expect([off.idleCompaction, off.compactIdleThreads]).toEqual(["off", false]);
    expect(patch(off, { compactIdleThreads: false }).idleCompaction).toBe("off");
    const on = patch(off, { compactIdleThreads: true });
    expect([on.idleCompaction, on.compactIdleThreads]).toEqual(["beforeCacheExpires", true]);
  });
  it("changes a cleanup rule without replacing the machine's other rules", () => {
    const retained = { worktreeOnMerge: true, logsAfterDays: 30 };
    const enabled = fromDefaults({ storageCleanup: { worktreeAfterDays: 8, ...retained } });
    expect(patch(enabled, { storageCleanup: { worktreeAfterDays: null } }).storageCleanup).toEqual({
      ...defaults.storageCleanup, worktreeAfterDays: null, ...retained,
    });
  });
  it("replaces a source control host's patched field so a cleared account pin does not survive", () => {
    const hosts = { "github.com": { account: "work", enabled: true } };
    const pinned = fromDefaults(github({ hosts, tokens: {} }));
    const unpinned = patch(pinned, github({ hosts: { "github.com": { enabled: false } } }));
    expect(unpinned.sourceControlHosts.github).toEqual({ hosts: { "github.com": { enabled: false } }, tokens: {} });
  });
  it("preserves other projects' boolean overrides across separate updates and resets", () => {
    const first = ProjectId.make("first-project");
    const second = ProjectId.make("second-project");
    const overrides = (id: ProjectId, value: false | null) => ({
      projectAutoPullOverrides: { [id]: value }, projectAgentBrowserAccessOverrides: { [id]: value },
    });
    const initial = fromDefaults({ defaultAutoPull: true, ...overrides(first, false) });
    const updated = patch(initial, overrides(second, false));
    const both = { [first]: false, [second]: false };
    expect(updated.projectAutoPullOverrides).toEqual(both);
    expect(updated.projectAgentBrowserAccessOverrides).toEqual(both);
    const reset = patch(updated, overrides(first, null));
    expect(reset.defaultAutoPull).toBe(true);
    expect(reset.projectAutoPullOverrides).toEqual({ [second]: false });
    expect(reset.projectAgentBrowserAccessOverrides).toEqual({ [second]: false });
    expect(updated.projectAutoPullOverrides).toEqual(both);
  });

  const model = "gpt-5.4-mini";
  const options = (fast: boolean) => [{ id: "reasoningEffort", value: "high" }, { id: "fastMode", value: fast }];
  const select = (textGenerationModelSelection: NonNullable<ServerSettingsPatch["textGenerationModelSelection"]>) => {
    const current = { ...defaults, textGenerationModelSelection: createModelSelection(codex, model, options(true)) };
    return patch(current, { textGenerationModelSelection }).textGenerationModelSelection;
  };
  it("still deep merges text generation selection when only options are provided", () => {
    expect(select({ options: [{ id: "fastMode", value: false }] })).toEqual({
      instanceId: "codex", model, options: options(false),
    });
  });
  it("replaces text generation selection across providers without leaking stale options", () => {
    expect(select({ instanceId: ProviderInstanceId.make("opencode"), model: "openai/gpt-5" }))
      .toEqual({ instanceId: "opencode", model: "openai/gpt-5" });
  });
  it("replaces providerInstances maps so omitted instance fields are cleared", () => {
    const instance = () => ({ driver, displayName: "Codex Work", enabled: true, config: { homePath: "~/.codex" } });
    const current = { ...defaults, providerInstances: { [codex]: { ...instance(), accentColor: "#7c3aed" } } };
    const next = patch(current, { providerInstances: { [codex]: instance() } });
    expect(next.providerInstances[codex]).toEqual(instance());
  });

  const editProject = (entry: ProjectEntry) => {
    const original = { newWorktreesStartFromOrigin: true, providerInstances: disabledProvider() };
    const current = { ...defaults, projectSettingsOverrides: { [projectA]: original } };
    return patch(current, projectPatch(entry)).projectSettingsOverrides[projectA];
  };
  it("keeps a project's providerInstances override when a patch entry omits the key", () => {
    expect(editProject({ newWorktreesStartFromOrigin: false })).toEqual({
      newWorktreesStartFromOrigin: false, providerInstances: disabledProvider(),
    });
  });
  it("clears a project's providerInstances override when a patch entry sends an empty map", () => {
    expect(editProject({ newWorktreesStartFromOrigin: true, providerInstances: {} })).toEqual({
      newWorktreesStartFromOrigin: true, providerInstances: {},
    });
  });
  it("upserts and removes usageLimitSources per entry so concurrent edits cannot clobber", () => {
    const hubA = UsageLimitSourceId.make("cliproxy-a");
    const hubB = UsageLimitSourceId.make("cliproxy-b");
    const source = (url: string) => ({ kind: "cliproxy" as const, url, managementKey: "secret", enabled: true });
    const current = { ...defaults, usageLimitSources: { [hubA]: source("http://a:8318") } };
    const added = patch(current, { usageLimitSources: { [hubB]: source("http://b:8318") } });
    expect(Object.keys(added.usageLimitSources)).toEqual([hubA, hubB]);
    expect(Object.keys(patch(added, { usageLimitSources: { [hubA]: null } }).usageLimitSources)).toEqual([hubB]);
  });
  it("merges secret provider edits without removing other providers", () => {
    const first = SecretProviderId.make("first");
    const second = SecretProviderId.make("second");
    const config = { kind: SecretProviderKind.make("one_password"), label: "Vault", config: { account: "account" } };
    const current = { ...defaults, secretProviders: { [first]: config } };
    const added = patch(current, { secretProviders: { [second]: config } });
    expect(Object.keys(added.secretProviders)).toEqual([first, second]);
    expect(Object.keys(patch(added, { secretProviders: { [first]: null } }).secretProviders)).toEqual([second]);
  });
  it("replaces and removes individual usage prices without clobbering other models", () => {
    const prices = { inputCostPerMillionTokens: 2, outputCostPerMillionTokens: 8 };
    const cached = { ...prices, cacheReadCostPerMillionTokens: 0.5 };
    const current = fromDefaults({ usagePriceOverrides: { "example-model": cached } });
    const added = patch(current, { usagePriceOverrides: { "other-model": prices } });
    const replaced = patch(added, { usagePriceOverrides: { "example-model": prices } });
    expect(replaced.usagePriceOverrides).toEqual({ "example-model": prices, "other-model": prices });
    const removed = patch(replaced, { usagePriceOverrides: { "example-model": null } });
    expect(removed.usagePriceOverrides).toEqual({ "other-model": prices });
    expect(current.usagePriceOverrides["example-model"]?.cacheReadCostPerMillionTokens).toBe(0.5);
  });

  const fetchEvery = (s: number) => ({ automaticGitFetchInterval: seconds(s) });
  const intervals = (s: number) => ({ ...fetchEvery(s), providerHealthRefreshInterval: minutes(4) });
  const preset = (profile: "balanced" | "battery-saver") => ({ schemaVersion: 1, profile, overrides: {} } as const);
  const custom = (baseProfile: "balanced" | "battery-saver" | "performance", overrides: ReturnType<typeof fetchEvery>) =>
    ({ schemaVersion: 1, profile: "custom", baseProfile, overrides } as const);
  function expectPreset(next: ServerSettings, profile: "balanced" | "battery-saver", ms: number) {
    expect(next.backgroundActivity).toEqual(preset(profile));
    expect(next.backgroundActivityProfile).toBe(profile);
    expect(toMillis(next.automaticGitFetchInterval)).toBe(ms);
  }
  it("stores background activity profiles as a versioned object and syncs legacy aliases", () => {
    const next = fromDefaults({ backgroundActivity: preset("battery-saver") });
    expectPreset(next, "battery-saver", 0);
    expect(toMillis(next.providerHealthRefreshInterval)).toBe(toMillis(minutes(15)));
  });
  it("turns legacy interval patches into custom background activity overrides", () => {
    const next = fromDefaults(fetchEvery(15));
    expect(next.backgroundActivity).toEqual(custom("balanced", fetchEvery(15)));
    expect(resolveServerBackgroundActivitySettings(next).profile).toBe("balanced");
    expect(toMillis(resolveServerBackgroundActivitySettings(next).automaticGitFetchInterval)).toBe(15_000);
  });
  it("preserves legacy background activity settings when applying an unrelated patch", () => {
    const current = { ...defaults, backgroundActivityProfile: "performance" as const, ...intervals(7) };
    const next = patch(current, { sourceControlWriterModelSelection: createModelSelection(codex, model) });
    expect(next.backgroundActivity).toEqual(custom("performance", intervals(7)));
    expect(next.backgroundActivityProfile).toBe("performance");
    expect(toMillis(next.automaticGitFetchInterval)).toBe(7_000);
    expect(toMillis(next.providerHealthRefreshInterval)).toBe(240_000);
  });
  it("does not reactivate dormant overrides from a concrete profile", () => {
    const backgroundActivity = { ...preset("battery-saver"), overrides: { providerHealthRefreshInterval: seconds(5) } };
    const next = patch({ ...defaults, backgroundActivity }, fetchEvery(15));
    expect(next.backgroundActivity).toEqual(custom("battery-saver", fetchEvery(15)));
  });
  it("prefers structured background activity settings over legacy aliases", () => {
    const next = fromDefaults({
      backgroundActivity: preset("battery-saver"), ...fetchEvery(5), backgroundActivityProfile: "performance",
    });
    expectPreset(next, "battery-saver", 0);
  });
  it("reconciles custom background activity back to a preset when overrides match the preset", () => {
    expectPreset(patch(fromDefaults(fetchEvery(15)), fetchEvery(30)), "balanced", 30_000);
  });
  it("replaces the complete background override record", () => {
    const overrides = { ...fetchEvery(15), providerHealthRefreshInterval: minutes(3) };
    const current = fromDefaults({ backgroundActivity: custom("balanced", overrides) });
    const next = patch(current, { backgroundActivity: { overrides: fetchEvery(10) } });
    expect(next.backgroundActivity).toEqual(custom("balanced", fetchEvery(10)));
  });
  it("keeps interval overrides supplied with a profile patch", () => {
    const next = fromDefaults({ backgroundActivityProfile: "performance", ...intervals(0) });
    expect(next.backgroundActivity).toEqual(custom("performance", intervals(0)));
  });
});

describe("worktreesDirectory", () => {
  it("remembers previous custom locations so their worktrees stay managed", () => {
    let current = defaults;
    for (const [worktreesDirectory, previous] of [
      ["/a", []], ["/b", ["/a"]], ["", ["/a", "/b"]], ["/a", ["/b"]],
    ] as const) {
      current = patch(current, { worktreesDirectory });
      expect(current.previousWorktreesDirectories).toEqual(previous);
    }
  });
});

describe("synchronized model preferences", () => {
  const provider = work;
  const sol = { provider, model: "sol" };
  const astra = { provider, model: "astra" };
  const favorites = (entry: typeof sol, favorite: boolean) => ({ setModelFavorites: [{ ...entry, favorite }] });
  const legacy = {
    favorites: [sol],
    providerModelPreferences: { [provider]: { hiddenModels: ["astra"], modelOrder: ["sol"] } },
  };
  const migrate = () => fromDefaults({ migrateModelPreferences: legacy });
  it("supports provider identifiers that match inherited object keys", () => {
    const inherited = ProviderInstanceId.make("toString");
    const next = fromDefaults({ setModelsHidden: [{ provider: inherited, model: "example", hidden: true }] });
    expect(next.providerModelPreferences?.[inherited]?.hiddenModels).toEqual(["example"]);
  });
  it("keeps concurrent adds and removes of the same favorite idempotent", () => {
    const add = favorites(sol, true);
    const first = fromDefaults(add);
    expect(patch(first, add).favorites).toEqual([sol]);
    const remove = favorites(sol, false);
    const removed = patch(first, remove);
    expect(patch(removed, remove).favorites).toEqual([]);
    expect(first.favorites).toEqual([sol]);
  });
  it("preserves unrelated models and providers during bulk visibility and order edits", () => {
    const other = ProviderInstanceId.make("claude_work");
    const initial = fromDefaults({
      providerModelPreferences: {
        ...legacy.providerModelPreferences,
        [other]: { hiddenModels: ["opus"], modelOrder: ["sonnet", "opus"] },
      },
    });
    const mobile = patch(initial, { setModelsHidden: [{ provider, model: "luna", hidden: true }] });
    const web = patch(mobile, {
      setModelsHidden: [{ ...astra, hidden: false }, { ...sol, hidden: true }],
      setProviderModelOrder: { provider, modelOrder: ["sol", "luna", "astra"] },
    });
    expect(initial.providerModelPreferences?.[provider]).toEqual(legacy.providerModelPreferences[provider]);
    const hiddenModels = ["luna", "sol"];
    expect(web.providerModelPreferences?.[provider]).toEqual({ hiddenModels, modelOrder: ["sol", "luna", "astra"] });
    expect(web.providerModelPreferences?.[other]).toEqual(initial.providerModelPreferences?.[other]);
    const cleared = patch(web, { setProviderModelOrder: { provider, modelOrder: [] } });
    expect(cleared.providerModelPreferences?.[provider]).toEqual({ hiddenModels, modelOrder: [] });
  });
  it("migrates saved lists", () => {
    expect(resolveModelPreferences(migrate())).toEqual(legacy);
  });
  it("keeps explicit clears when a delayed migration arrives from another device", () => {
    const cleared = fromDefaults({ favorites: [], providerModelPreferences: {} });
    expect(resolveModelPreferences(patch(cleared, { migrateModelPreferences: legacy }), legacy)).toEqual({
      favorites: [], providerModelPreferences: {},
    });
  });
  it("replaces visibility records so showing every model clears removed entries", () => {
    const cleared = patch(migrate(), { providerModelPreferences: {} });
    expect(cleared.providerModelPreferences).toEqual({});
    expect(cleared.favorites).toEqual(legacy.favorites);
  });
  it("sets favorites without losing changes from other clients", () => {
    const first = fromDefaults(favorites(sol, true));
    const second = patch(first, { ...favorites(astra, true), migrateModelPreferences: { favorites: [] } });
    expect(second.favorites).toEqual([sol, astra]);
    const removed = patch(second, favorites(sol, false));
    expect(removed.favorites).toEqual([astra]);
    expect(patch(removed, favorites(astra, false)).favorites).toEqual([]);
  });
  it("keeps the same model on different provider instances as separate favorites", () => {
    const personal = { provider: ProviderInstanceId.make("codex_personal"), model: "sol" };
    const first = fromDefaults(favorites(sol, true));
    const second = patch(first, favorites(personal, true));
    expect(second.favorites).toEqual([sol, personal]);
    expect(patch(second, favorites(sol, false)).favorites).toEqual([personal]);
  });
});

it("rejects reserved hub keys before merging even a mixed settings patch", () => {
  const folded = { ...defaults, projectSettingsFolded: true };
  for (const key of ["memoryHub", "memoryHubVersion"]) {
    const changes = { standingInstructions: "must not land", [key]: undefined };
    expect(() => patch(folded, changes)).toThrow("dedicated transition");
    expect(folded.standingInstructions).not.toBe("must not land");
  }
});

describe("channel automatic placement opt-in", () => {
  it("persists both directions without replacing independent settings", () => {
    let current = { ...defaults, memoryEnabled: false };
    for (const channelAutoPlacement of [true, false]) {
      current = patch(current, { channelAutoPlacement });
      expect(current.channelAutoPlacement).toBe(channelAutoPlacement);
      expect(current.memoryEnabled).toBe(false);
    }
  });
});

it("keeps Connect standing consent across unrelated hub patches and supports withdrawal", () => {
  const allowed = fromDefaults({ hub: { connectDevicesHubProxy: true } });
  const changed = patch(allowed, { hub: { cloudHolder: "auto" } });
  expect(changed.hub.connectDevicesHubProxy).toBe(true);
  const disabled = patch(changed, { hub: { connectDevicesHubProxy: false } });
  expect(disabled.hub).toEqual({ ...changed.hub, connectDevicesHubProxy: false });
});

it("defaults older settings and replaces the disabled global skills list through a patch", () => {
  expect(decodeSync(ServerSettings)({}).disabledGlobalSkills).toEqual([]);
  const next = fromDefaults(decodeSync(ServerSettingsPatch)({ disabledGlobalSkills: ["goat:one"] }));
  expect(next.disabledGlobalSkills).toEqual(["goat:one"]);
  expect(patch(next, { disabledGlobalSkills: [] }).disabledGlobalSkills).toEqual([]);
});

it("merges offered source control hosts per host, so turning one off keeps the others", () => {
  const off = fromDefaults({ offeredSourceControlProviders: { gitlab: false } });
  const both = patch(off, { offeredSourceControlProviders: { bitbucket: false } });
  expect(both.offeredSourceControlProviders).toEqual({ gitlab: false, bitbucket: false });
  const on = patch(both, { offeredSourceControlProviders: { gitlab: true } });
  expect(on.offeredSourceControlProviders).toEqual({ gitlab: true, bitbucket: false });
});

it("replaces and removes MCP servers by name without disturbing other entries", () => {
  const local = { enabled: true, transport: "stdio" as const, command: "first", args: [], env: { OLD: "x" } };
  const other = { enabled: true, transport: "http" as const, url: "https://example.test", headers: {} };
  const current = { ...defaults, mcpServers: { local, other } };
  const replacement = { ...local, command: "second", env: {} };
  const replaced = patch(current, { mcpServers: { local: replacement } });
  expect(replaced.mcpServers).toEqual({ local: replacement, other });
  expect(patch(current, { mcpServers: { local: null } }).mcpServers).toEqual({ other });
});

it("keeps a source control host's saved tokens when a patch sets another host's token", () => {
  const reference = { provider: "vault", reference: "github/token" };
  const saved = fromDefaults(github({ tokens: { "github.com": reference } }));
  for (const [tokens, expected] of [
    [{ "ghe.example": "x" }, { "github.com": reference, "ghe.example": "x" }],
    [{ " GitHub.com ": "ghp_new" }, { "github.com": "ghp_new" }],
    [{}, {}], [reference, reference],
  ] as const) {
    expect(patch(saved, github({ tokens })).sourceControlHosts.github?.tokens).toEqual(expected);
  }
});

describe("project built-in skill overrides", () => {
  const skill = "goat-discipline";
  const newer = () => ({ "skill-from-a-newer-build": {} });
  const builtInSkills = { [skill]: { enabled: false }, ...newer() };
  const optedOut = {
    ...defaults, projectSettingsOverrides: { [projectA]: { newWorktreesStartFromOrigin: false, builtInSkills } },
  };
  const enabled = (settings: ServerSettings, project: ProjectId | null) =>
    resolveProjectBuiltInSkillEnabled(settings, project, skill);
  const edit = (entry: ProjectEntry) => patch(optedOut, projectPatch(entry));
  it("switches a skill off for one project and leaves others on the environment value", () => {
    expect(enabled(optedOut, projectA)).toBe(false);
    expect(enabled(optedOut, projectB)).toBe(true);
    expect(enabled(optedOut, null)).toBe(true);
    const environmentOff = { ...optedOut, disabledBuiltInSkills: [skill] };
    expect(enabled(environmentOff, projectB)).toBe(false);
    const projectOn = patch(environmentOff, {
      projectSettingsOverrides: { [projectB]: { builtInSkills: { [skill]: { enabled: true } } } },
    });
    expect(enabled(projectOn, projectB)).toBe(true);
  });
  it("re-enables by returning the project to the environment value", () => {
    const reset = edit({ newWorktreesStartFromOrigin: false, builtInSkills: newer() });
    expect(enabled(reset, projectA)).toBe(true);
    expect(reset.projectSettingsOverrides[projectA]?.builtInSkills).toEqual(newer());
  });
  it("keeps the opt-out when an older client rewrites the project's entry without the field", () => {
    const edited = edit({ newWorktreesStartFromOrigin: true });
    expect(edited.projectSettingsOverrides[projectA]).toEqual({ newWorktreesStartFromOrigin: true, builtInSkills });
  });
  it("keeps the opt-out when an older client clears its last visible project override", () => {
    const cleared = edit(null);
    expect(cleared.projectSettingsOverrides[projectA]).toEqual({ builtInSkills });
    expect(enabled(cleared, projectA)).toBe(false);
  });
  it("removes a deleted project's whole entry, skill and provider overrides included", () => {
    const current = edit({ builtInSkills: { [skill]: { enabled: false } }, providerInstances: disabledProvider() });
    expect(patch(current, projectPatch(PROJECT_SETTINGS_OVERRIDES_REMOVAL)).projectSettingsOverrides).toEqual({});
  });
});
