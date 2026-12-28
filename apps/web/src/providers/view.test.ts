// The provider screens' decisions (providers/view.ts) on the boards' fake data: what counts as added, each state's
// dot and next step, the catalog's sections and actions, the first-run list.
import { describe, expect, it } from "vitest";
import { DEMO_REGISTRY, demoProviderEntries, firstRunProviderEntries } from "../host/fakeProviders.ts";
import { SEPARATE_ACCOUNT_DRIVERS, addedProviders, catalog, customAcpInstanceId, detected, enableBody, isNonReinstallableFailure, moveProvider, nextInstanceId, providerState, readyNote, registryInstanceId, rowLine, titleParts, unchecked } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { driverLabel } from "./catalogMeta.ts";

const AT = "2026-11-29T00:00:00.000Z";
const demo = () => demoProviderEntries(AT);
const byId = (list: ServerProviderEntry[], id: string) => list.find((e) => e.instanceId === id)!;

it("does not offer retired providers, but still names historical drivers", () => {
  const registry = [{ ...DEMO_REGISTRY[0]!, id: "gemini", name: "Gemini CLI" }];
  const retired = [
    { ...byId(demo(), "codex"), driver: "cursor", instanceId: "cursor" },
    { ...byId(demo(), "codex"), driver: "acpRegistry", instanceId: "acp-gemini", acpAgentId: "gemini" },
  ];
  const entries = [...demo(), ...retired];
  const choices = catalog(entries, [], registry, "all", "").map((item) => item.key);
  expect(choices).not.toContain("cursor");
  expect(choices).not.toContain("cursorCloud");
  expect(choices).not.toContain("acp:gemini");
  expect(addedProviders(entries, []).map((entry) => entry.instanceId)).not.toContain("cursor");
  expect(addedProviders(entries, []).map((entry) => entry.instanceId)).not.toContain("acp-gemini");
  expect(driverLabel("cursor")).toBe("Cursor");
  expect(driverLabel("gemini-cli")).toBe("Gemini CLI");
});

describe("added providers", () => {
  it("switched on or configured providers are added; off defaults are not, unless switched off from their page", () => {
    const ids = addedProviders(demo(), []).map((e) => e.instanceId);
    expect(ids).toEqual(["codex", "codex-2", "claudeAgent", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"]);
    expect(addedProviders(demo(), ["grok"]).map((e) => e.instanceId)).toContain("grok");
    const kimiOff = demo().map((e) => (e.instanceId === "acp-kimi-code" ? { ...e, enabled: false } : e));
    expect(addedProviders(kimiOff, []).map((e) => e.instanceId)).toContain("acp-kimi-code"); // a registry agent stays configured
    expect(addedProviders(kimiOff, [], ["acp-kimi-code"]).map((e) => e.instanceId)).not.toContain("acp-kimi-code"); // removed here
    expect(addedProviders(demo(), [], ["acp-kimi-code"]).map((e) => e.instanceId)).toContain("acp-kimi-code"); // switched on elsewhere: back
    expect(catalog(kimiOff, [], DEMO_REGISTRY, "all", "", ["acp-kimi-code"]).find((i) => i.key === "acp:kimi-code")).toMatchObject({ action: { kind: "registry" } });
  });

  it("follows the person's provider order: listed ones first, new ones after in the built-in order, removed ones skipped (#4257)", () => {
    const ids = addedProviders(demo(), [], [], ["omo", "pi", "gone-instance", "claudeAgent"]).map((e) => e.instanceId);
    expect(ids).toEqual(["omo", "pi", "claudeAgent", "codex", "codex-2", "opencode", "antigravity", "acp-kimi-code", "acp-kilo"]);
    // A listed provider that is not added stays out.
    expect(addedProviders(demo(), [], [], ["muse", "omo"]).map((e) => e.instanceId).slice(0, 2)).toEqual(["omo", "codex"]);
  });

  it("moves one provider to a new position and leaves an unknown one alone", () => {
    expect(moveProvider(["a", "b", "c", "d"], "a", 2)).toEqual(["b", "c", "a", "d"]);
    expect(moveProvider(["a", "b", "c"], "c", 0)).toEqual(["c", "a", "b"]);
    expect(moveProvider(["a", "b", "c"], "b", 9)).toEqual(["a", "c", "b"]);
    expect(moveProvider(["a", "b"], "x", 0)).toEqual(["a", "b"]);
  });
});

describe("state", () => {
  it("names the next step with the board colours (sign-in in the amber of needs you, owner 2026-12-25; install blue; issue 4258)", () => {
    const list = demo();
    expect(providerState(byId(list, "codex"))).toMatchObject({ dot: "green", word: "Ready", need: "none" });
    expect(providerState(byId(list, "claudeAgent"))).toMatchObject({ dot: "needs", word: "Needs sign-in", need: "sign-in" });
    expect(providerState(byId(list, "antigravity"))).toMatchObject({ dot: "needs", need: "sign-in" }); // pending engine sign-in link
    expect(providerState(byId(list, "omo"))).toMatchObject({ dot: "red", word: "Needs repair", need: "repair" });
    // Real host, Claude without sign-in: status error + unauthenticated -> sign in first.
    expect(providerState({ ...byId(list, "claudeAgent"), probe: { ...byId(list, "claudeAgent").probe, status: "error", message: "Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude." } }))
      .toMatchObject({ dot: "needs", need: "sign-in" });
    expect(providerState(byId(list, "muse"))).toMatchObject({ dot: "grey", word: "Off" });
    expect(providerState({ ...byId(list, "muse"), enabled: true })).toMatchObject({ dot: "blue", word: "Not installed", need: "install" });
    // No one-click install either: still "Not installed", never a red "Not found" (issue 4258).
    expect(providerState({ ...byId(list, "muse"), enabled: true, setup: { canAuthenticate: true, canInstall: false } }))
      .toMatchObject({ dot: "blue", word: "Not installed", need: "install" });
    expect(providerState(byId(list, "acp-kilo"))).toMatchObject({ busy: "installing", word: "Installing · 62%" });
    expect(providerState({ ...byId(list, "codex"), probe: { ...byId(list, "codex").probe, status: "warning", auth: { status: "unknown" } } }))
      .toMatchObject({ dot: "grey", word: "Status unknown", need: "unknown" });
    expect(rowLine(byId(list, "codex"))).toBe("Ready · ChatGPT Pro");
    // Real host: a Codex instance routed through a local endpoint needs no OpenAI sign-in (v1 routed Codex).
    const routed = { ...byId(list, "codex-2"), probe: { ...byId(list, "codex-2").probe, auth: { status: "unknown" as const, endpoint: "http://127.0.0.1:10100" } } };
    expect(providerState(routed)).toMatchObject({ word: "Ready", need: "none" });
    expect(rowLine(routed)).toBe("Ready · routed through 127.0.0.1:10100");
    expect(providerState({ ...byId(list, "codex"), probe: { ...byId(list, "codex").probe, status: "warning", message: "Checking status…" } }))
      .toMatchObject({ dot: "grey", word: "Checking…" });
  });

  it("a ready provider shows what its check said, such as an agent with no full-access mode (v1 providerStatus.ts:97-107)", () => {
    const list = demo();
    const note = "This agent has no full-access mode. Full access keeps its \"Ask\" mode, and GOAT approves the permission requests the agent sends.";
    const kimi = byId(list, "acp-kimi-code");
    const noted = { ...kimi, probe: { ...kimi.probe, status: "ready" as const, auth: { status: "unknown" as const }, message: note } };
    expect(providerState(noted)).toMatchObject({ word: "Ready" });
    expect(readyNote(noted)).toBe(note);
    expect(readyNote({ ...noted, enabled: false })).toBeNull();
    const { message: _note, ...quiet } = noted.probe;
    expect(readyNote({ ...noted, probe: quiet })).toBeNull();
    // Other states carry their message in their own banner or card.
    expect(readyNote({ ...noted, probe: { ...noted.probe, status: "error" as const } })).toBeNull();
  });
});

describe("catalog", () => {
  it("installed but not added first, added kinds after them, then installs, presets and registry agents", () => {
    const items = catalog(demo(), [], DEMO_REGISTRY, "all", "");
    const mac = items.filter((i) => i.section === "mac");
    expect(mac.slice(0, 2).map((i) => [i.key, i.badge, i.action.kind])).toEqual([["grok", "Installed", "enable"], ["fx", "Installed", "enable"]]);
    expect(mac.find((i) => i.key === "codex")).toMatchObject({ badge: "Added", blurb: "Already added: 2 accounts." });
    const more = items.filter((i) => i.section === "more");
    expect(more.find((i) => i.key === "muse")).toMatchObject({ badge: "1-click install", action: { kind: "install", instanceId: "muse" } });
    expect(more.find((i) => i.key === "preset:omp")).toMatchObject({ badge: "Local preset", action: { kind: "localPreset", presetId: "omp", text: "curl -fsSL https://omp.sh/install | sh" } });
    expect(more.find((i) => i.key === "preset:minimax-code")).toMatchObject({ badge: "Local preset", action: { kind: "localPreset", presetId: "minimax-code" } });
    expect(customAcpInstanceId(demo(), "My Custom Agent")).toBe("acpRegistry_my_custom_agent");
    expect(more.find((i) => i.key === "acp:kiro")).toMatchObject({ action: { kind: "registry", agentId: "kiro" } });
    expect(items.find((i) => i.key === "acp:kimi-code")).toMatchObject({ badge: "Added", section: "mac" });
    // Cloud: platforms under All, counterparts only under the Cloud filter (principle 9); never addable in Part 2.
    expect(items.map((i) => i.key)).toContain("devinCloud");
    expect(items.map((i) => i.key)).not.toContain("claudeCloud");
    const cloud = catalog(demo(), [], DEMO_REGISTRY, "cloud", "");
    expect(cloud.map((i) => i.key).sort()).toEqual(["claudeCloud", "devinCloud"]);
    expect(cloud.every((i) => i.action.kind === "none")).toBe(true);
    expect(catalog(demo(), [], DEMO_REGISTRY, "ready", "").every((i) => i.installed)).toBe(true);
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "qwen").map((i) => i.key)).toEqual(["acp:qwen-code"]);
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "claude cloud").map((i) => i.key)).toEqual(["claudeCloud"]); // searchable under All
  });
  it("matches normalized preset and registry keys without letting internal prefixes match", () => {
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "omp").map((i) => [i.key, i.name])).toEqual([["preset:omp", "Oh My Pi"]]);
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "qwen-code").map((i) => i.key)).toEqual(["acp:qwen-code"]);
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "preset:")).toEqual([]);
    expect(catalog(demo(), [], DEMO_REGISTRY, "all", "acp:")).toEqual([]);
  });
  it("drivers this host build lacks show why they cannot be added", () => {
    const unserved = demo().map((e) => (e.instanceId === "muse" ? { ...e, probe: { ...e.probe, status: "disabled" as const, message: "This GOAT build does not include the Muse driver yet." } } : e));
    expect(catalog(unserved, [], [], "all", "").find((i) => i.key === "muse")).toMatchObject({ badge: "Not in this build", action: { kind: "none" } });
    // A host that reports only Codex (lane E slice 1): every other local kind is still in the catalog, with the reason.
    const codexOnly = demo().filter((e) => e.instanceId === "codex");
    const items = catalog(codexOnly, [], [], "all", "");
    const local = ["codex", "claudeAgent", "grok", "fx", "antigravity", "opencode", "muse", "pi", "omo"];
    expect(local.every((k) => items.some((i) => i.key === k))).toBe(true);
    expect(items.find((i) => i.key === "claudeAgent")).toMatchObject({ badge: "Not in this build", action: { kind: "none", reason: "This GOAT build does not include the Claude driver yet." } });
  });
});

describe("switched-off instances", () => {
  it("their install state is unknown (status-only rows); turning one on keeps its stored name and agent", () => {
    const off = demo().map((e) => (e.instanceId === "grok" ? { ...e, probe: { ...e.probe, status: "disabled" as const } } : e));
    expect(catalog(off, [], [], "all", "").find((i) => i.key === "grok")).toMatchObject({ badge: "Not checked", installed: false, action: { kind: "enable" } });
    expect(detected(off, []).map((e) => e.instanceId)).not.toContain("grok");
    expect(unchecked(off, []).map((e) => e.instanceId)).toEqual(["grok"]);
    expect(enableBody({ ...byId(demo(), "codex"), enabled: false })).toEqual({ instanceId: "codex", driver: "codex", enabled: true, displayName: "Personal" });
    expect(enableBody(byId(demo(), "acp-kimi-code"))).toMatchObject({ acpAgentId: "kimi-code", displayName: "Kimi Code" });
  });
});

describe("first run and accounts", () => {
  it("keeps unnamed accounts and allocates ids case-insensitively", () => {
    const { displayName: _name, ...base } = byId(demo(), "codex-2");
    const unnamed = { ...base, instanceId: "CODEX-2", enabled: false, probe: { ...base.probe, auth: { status: "unauthenticated" as const } } };
    expect(nextInstanceId([unnamed], "codex")).toBe("codex-3");
    expect(addedProviders([unnamed], []).map((e) => e.instanceId)).toContain("CODEX-2");
  });

  it("prefers a typed name to the host automatic account name", () => {
    const { displayName: _name, ...base } = byId(demo(), "codex-2");
    const account = { ...base, accountName: "j•••@example.com" };
    expect(titleParts(account).account).toBe("j•••@example.com");
    expect(titleParts({ ...account, displayName: "Work" }).account).toBe("Work");
  });
  it("lists installed, not added built-ins; the next account gets a free id", () => {
    expect(detected(firstRunProviderEntries(AT), []).map((e) => e.instanceId)).toEqual(["codex", "claudeAgent"]);
    expect(detected(demo(), [])).toEqual(expect.arrayContaining([expect.objectContaining({ instanceId: "grok" }), expect.objectContaining({ instanceId: "fx" })]));
    expect(nextInstanceId(demo(), "codex")).toBe("codex-3");
    expect(nextInstanceId(demo(), "claudeAgent")).toBe("claudeAgent-2");
    expect(nextInstanceId(demo(), "antigravity")).toBe("antigravity-2");
  });

  it("unlocks multi-account UI only for drivers with isolated per-instance credentials", () => {
    for (const driver of ["codex", "claudeAgent", "antigravity", "grok"]) {
      expect(SEPARATE_ACCOUNT_DRIVERS.has(driver)).toBe(true);
    }
    for (const driver of ["fx", "opencode", "muse", "pi", "omo", "acpRegistry"]) {
      expect(SEPARATE_ACCOUNT_DRIVERS.has(driver)).toBe(false);
    }
  });
});


describe("registry instance ids", () => {
  const HOST_RULE = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/; // goat2-host providers/mod.rs valid_instance_id
  it("names a new agent after v1's rule and always passes the host's id rule", () => {
    expect(registryInstanceId(demo(), "qwen-code", "Qwen Code")).toBe("acpRegistry_qwen_code");
    // Registry ids may hold '.' and run to 128 characters; the instance id never copies them.
    const long = registryInstanceId(demo(), `dev.example.${"x".repeat(116)}`, "Example Agent v2.1 ".repeat(8));
    expect(long).toMatch(HOST_RULE);
    expect(registryInstanceId(demo(), "zh.agent", "通义灵码")).toBe("acpRegistry_zh_agent"); // no latin name: the agent id
    expect(registryInstanceId(demo(), "日本", "日本")).toBe("acpRegistry_agent");
  });
  it("keeps an agent's existing instance and avoids taken ids, ignoring letter case", () => {
    expect(registryInstanceId(demo(), "kimi-code", "Kimi Code")).toBe("acp-kimi-code");
    const taken = [...demo(), { ...byId(demo(), "acp-kilo"), instanceId: "ACPREGISTRY_KIRO_CLI", acpAgentId: "other" }];
    expect(registryInstanceId(taken, "kiro", "Kiro CLI")).toBe("acpRegistry_kiro_cli_2");
  });
});

describe("registry instance ids already handed out", () => {
  it("never hands a reserved id to another agent, and gives the same agent its id again", () => {
    const reserved = new Map([["kiro", "acpRegistry_kiro_cli"]]);
    expect(registryInstanceId(demo(), "kiro.fork", "Kiro CLI", reserved)).toBe("acpRegistry_kiro_cli_2");
    expect(registryInstanceId(demo(), "kiro", "Kiro CLI", reserved)).toBe("acpRegistry_kiro_cli");
    expect(registryInstanceId(demo(), "kimi-code", "Kimi Code", reserved)).toBe("acp-kimi-code"); // already listed wins
  });
});

describe("registry instance ids: superseded reservations", () => {
  it("never gives an id handed out earlier to another agent, even after its agent moved on to another instance", () => {
    // kiro was handed acpRegistry_kiro_cli, then re-added onto a listed instance: the map points elsewhere now.
    const reserved = new Map([["kiro", "kiro-listed"]]);
    const handedOut = new Set(["acpRegistry_kiro_cli", "kiro-listed"]);
    expect(registryInstanceId(demo(), "kiro.fork", "Kiro CLI", reserved, handedOut)).toBe("acpRegistry_kiro_cli_2");
  });
});

describe("registry instance ids: a held id taken meanwhile", () => {
  it("drops a held id once the list shows it for another agent", () => {
    const other = { ...byId(demo(), "acp-kilo"), instanceId: "acpRegistry_kiro_cli", acpAgentId: "someone-else" };
    const reserved = new Map([["kiro", "acpRegistry_kiro_cli"]]);
    const handedOut = new Set(["acpRegistry_kiro_cli"]);
    expect(registryInstanceId([...demo(), other], "kiro", "Kiro CLI", reserved, handedOut)).toBe("acpRegistry_kiro_cli_2");
  });
});

describe("isNonReinstallableFailure (#6803)", () => {
  it("identifies home materialization and private-home failures without suppressing CLI failures", () => {
    expect(isNonReinstallableFailure("Failed to materialize the Codex shadow home: 'config.toml' already exists.")).toBe(true);
    expect(isNonReinstallableFailure("Could not prepare this provider's private home folder.")).toBe(true);
    expect(isNonReinstallableFailure("GOAT 2 could not make its Claude home private to this user.")).toBe(true);
    expect(isNonReinstallableFailure("symlinks are not supported on this platform yet")).toBe(true);
    expect(isNonReinstallableFailure("Codex app-server provider probe failed: exit code 1.")).toBe(false);
    expect(isNonReinstallableFailure(null)).toBe(false);
    expect(isNonReinstallableFailure(undefined)).toBe(false);
  });
});

describe("capability-driven cloud exclusion in local lists", () => {
  it("excludes providers whose capabilities.sessions.executionLocation is cloud from local catalog, detected, and unchecked", () => {
    const base = byId(demo(), "codex");
    const cloudEntry = {
      ...base,
      instanceId: "grokCloud",
      driver: "grokCloud",
      enabled: false,
      capabilities: {
        ...base.capabilities,
        sessions: { ...base.capabilities.sessions, executionLocation: "cloud" as const },
      },
    };
    const entries = [...demo(), cloudEntry];
    expect(detected(entries, []).some((e) => e.instanceId === "grokCloud")).toBe(false);
    expect(unchecked(entries, []).some((e) => e.instanceId === "grokCloud")).toBe(false);
    expect(catalog(entries, [], [], "all", "").some((item) => item.key === "grokCloud")).toBe(false);
  });
});
