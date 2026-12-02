// The fake host's provider data passes v1's own schemas where it enters the lifted screens: every entry becomes a v1
// ServerProvider, registry/auth/install values decode as v1 results, and host instances fold into v1 settings rows.
import { describe, expect, it } from "vitest";
import * as Schema from "effect/Schema";
import { AcpRegistrySearchResult, DEFAULT_SERVER_SETTINGS, ProviderAuthState, ProviderInstallState } from "@goat/contracts";
import { DEMO_REGISTRY, FakeProviders, demoProviderEntries } from "../../../host/fakeProviders.ts";
import { toServerProvider, unservedPlaceholders, withHostInstances, type Goat2ProviderEntry } from "./providerPort";
import { providerWorkspaceRefreshKey } from "../../packages/client-runtime/src/providerWorkspaceRefreshKey.ts";

const AT = "2026-11-29T00:00:00.000Z";
/** The demo scene with Codex as its implicit default slot (no account label), as a fresh host reports it. */
const plainDemo = () => demoProviderEntries(AT).map((e) => { if (e.instanceId !== "codex") return e; const { displayName: _name, ...rest } = e; return rest; }) as unknown as Goat2ProviderEntry[];

describe("provider seam: fake host data through v1 schemas", () => {
  it("passes advertised slash commands and clears them when withdrawn", () => {
    const entry = plainDemo()[0]!;
    const advertised = { ...entry, probe: { ...entry.probe, slashCommands: [{ name: "compact", input: { hint: "notes" } }] } };
    expect(toServerProvider(advertised).slashCommands).toEqual([{ name: "compact", input: { hint: "notes" } }]);
    expect(toServerProvider(entry).slashCommands).toEqual([]);
  });
  it("carries machine and cwd inventories and catalog changes through the seam", () => {
    const base = plainDemo()[0]!;
    const entry = {
      ...base,
      probe: { ...base.probe, slashCommands: [{ name: "compact" }], skills: [] },
      workspaceSnapshots: [{ cwd: "/work", checkedAt: AT, slashCommands: [{ name: "review" }], skills: [] }],
      catalogDigest: "one",
    };
    const provider = toServerProvider(entry);
    expect(provider.slashCommands).toEqual([{ name: "compact" }]);
    expect(provider.workspaceSnapshots).toEqual(entry.workspaceSnapshots);
    expect(providerWorkspaceRefreshKey(provider)).not.toBe(providerWorkspaceRefreshKey(toServerProvider({ ...entry, catalogDigest: "two" })));
    expect(toServerProvider(base).slashCommands).toEqual([]);
  });
  it("every demo entry decodes as a v1 ServerProvider with the probe's state", () => {
    for (const entry of demoProviderEntries(AT)) {
      const p = toServerProvider(entry as unknown as Goat2ProviderEntry);
      expect(p.instanceId).toBe(entry.instanceId);
      expect(p.installed).toBe(entry.probe.installed);
      expect(p.auth.status).toBe(entry.probe.auth.status);
    }
  });
  it("registry search, auth and install values decode with v1's result schemas", () => {
    const f = new FakeProviders(demoProviderEntries(AT), DEMO_REGISTRY, { now: () => AT });
    const search = f.run({ type: "search_acp_registry", query: "" });
    expect(Schema.decodeUnknownSync(AcpRegistrySearchResult)(search?.ok ? search.value.registrySearch : null).agents).toHaveLength(4);
    const auth = f.run({ type: "provider_auth_start", instanceId: "claudeAgent" });
    expect(Schema.decodeUnknownSync(ProviderAuthState)(auth?.ok ? auth.value.authState : null).phase).toBe("waiting");
    const install = f.run({ type: "provider_install_start", instanceId: "muse" });
    expect(Schema.decodeUnknownSync(ProviderInstallState)(install?.ok ? install.value.installState : null).phase).toBe("downloading");
  });
  it("host instances fold into v1 settings: registry agents and named instances get rows, plain defaults stay implicit", () => {
    const s = withHostInstances(DEFAULT_SERVER_SETTINGS, plainDemo());
    expect(s.providerInstances["acp-kimi-code" as never]).toMatchObject({ driver: "acpRegistry", enabled: true, displayName: "Kimi Code", config: { agentId: "kimi-code" } });
    expect(s.providerInstances["codex" as never]).toBeUndefined();
    expect(withHostInstances(s, plainDemo())).toBe(s);
  });
  it("each host list replaces the instances: removed ones go, a cleared name clears, a plain default turns implicit again", () => {
    const entries = plainDemo();
    const named = entries.map((e) => (e.instanceId === "codex" ? { ...e, displayName: "Work Codex" } : e));
    const s = withHostInstances(DEFAULT_SERVER_SETTINGS, named);
    expect(s.providerInstances["codex" as never]).toMatchObject({ displayName: "Work Codex" });
    const kimi = s.providerInstances["acp-kimi-code" as never] as { config: Record<string, unknown> };
    const withExtra = { ...s, providerInstances: { ...s.providerInstances, ["acp-kimi-code" as never]: { ...kimi, config: { ...kimi.config, env: "x" } } } };
    const unnamed = (e: Goat2ProviderEntry): Goat2ProviderEntry => { const { displayName: _name, ...rest } = e; return rest; };
    const after = withHostInstances(withExtra, entries.filter((e) => e.instanceId !== "acp-kilo").map((e) => (e.instanceId === "acp-kimi-code" ? unnamed(e) : e)));
    expect(after.providerInstances["codex" as never]).toBeUndefined();
    expect(after.providerInstances["acp-kilo" as never]).toBeUndefined();
    expect(s.providerInstances["acp-kilo" as never]).toBeDefined();
    const kimiAfter = after.providerInstances["acp-kimi-code" as never] as Record<string, unknown>;
    expect(kimiAfter.displayName).toBeUndefined();
    expect(kimiAfter.config).toEqual({ env: "x", agentId: "kimi-code" });
  });
  it("a default slot with config of its own stays configured when its name is cleared (review 4)", () => {
    const entries = plainDemo();
    const named = withHostInstances(DEFAULT_SERVER_SETTINGS, entries.map((e) => (e.instanceId === "codex" ? { ...e, displayName: "Work Codex" } : e)));
    const codex = named.providerInstances["codex" as never] as Record<string, unknown>;
    const withConfig = { ...named, providerInstances: { ...named.providerInstances, ["codex" as never]: { ...codex, config: { binaryPath: "/opt/bin/codex" } } } };
    const after = withHostInstances(withConfig, entries).providerInstances["codex" as never] as Record<string, unknown>;
    expect(after).toMatchObject({ driver: "codex", enabled: true, config: { binaryPath: "/opt/bin/codex" } });
    expect(after.displayName).toBeUndefined();
  });
  it("drivers the host does not report show switched off with the reason; host entries win", () => {
    const codexOnly = demoProviderEntries(AT).filter((e) => e.instanceId === "codex") as unknown as Goat2ProviderEntry[];
    const placeholders = unservedPlaceholders(codexOnly, AT);
    expect(placeholders.map((p) => p.driver).sort()).toEqual(["antigravity", "claudeAgent", "claudeCloud", "cursor", "cursorCloud", "devinCloud", "fx", "grok", "muse", "omo", "opencode", "pi"]);
    const claude = toServerProvider(placeholders.find((p) => p.driver === "claudeAgent")!);
    expect(claude).toMatchObject({ enabled: false, installed: false, status: "disabled", message: "This GOAT build does not include the Claude driver yet." });
    expect(unservedPlaceholders(demoProviderEntries(AT) as unknown as Goat2ProviderEntry[], AT).map((p) => p.driver)).toEqual(["claudeCloud", "cursorCloud", "devinCloud"]);
  });
});
