// The provider adapter over the fake host: v1 method calls become the approved frames and come back as v1 results.
import { describe, expect, it, vi } from "vitest";
import { FakeHost } from "../host/fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "../host/fakeProviders.ts";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { hostProviderPort } from "./hostProviderPort.ts";
import type { ProviderAuthState, ProviderInstallState, ServerProviderEntry } from "./wire.ts";

const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const AT = "2026-11-29T00:00:00.000Z";
const setup = (opts: { providers?: boolean; connect?: "open" | "never" } = {}) => {
  const providers = new FakeProviders(demoProviderEntries(AT), undefined, { now: () => AT, stepMs: 2 });
  const fake = new FakeHost({ ...demoWorld(), ...(opts.providers === false ? {} : { providers }) }, { connect: opts.connect ?? "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { fake, client, providers, port: hostProviderPort(client) };
};
const LOCAL_KINDS = ["codex", "claudeAgent", "grok", "fx", "antigravity", "acpRegistry", "opencode", "cursor", "muse", "pi", "omo"];

describe("hostProviderPort + fake host", () => {
  it("creates only once per request and refuses another window without overwriting", async () => {
    const { port, fake, providers } = setup();
    await tick(5);
    const first = { instanceId: "codex-3", driver: "codex", enabled: true, displayName: "First", createOnly: true, clientRequestId: "first-create" };
    await port.call("goat2.setProviderInstance", first);
    await port.call("goat2.setProviderInstance", first);
    await expect(port.call("goat2.setProviderInstance", { ...first, instanceId: "CODEX-3", displayName: "Second", clientRequestId: "second-create" })).rejects.toMatchObject({ reason: "instance_exists" });
    expect(providers.entries.filter((e) => e.instanceId.toLowerCase() === "codex-3")).toMatchObject([{ displayName: "First" }]);
    expect(fake.received.filter((f) => f.type === "set_provider_instance").slice(-3)).toMatchObject([{ clientRequestId: "first-create", createOnly: true }, { clientRequestId: "first-create", createOnly: true }, { clientRequestId: "second-create", createOnly: true }]);
  });
  it("forwards cwd and instance when refreshing a workspace", async () => {
    const { port, fake } = setup();
    await tick(5);
    const result = await port.call("server.refreshProviders", { instanceId: "codex", cwd: "/work" }) as { providers: ServerProviderEntry[] };
    expect(fake.received.at(-1)).toMatchObject({ type: "refresh_providers", instanceId: "codex", cwd: "/work" });
    expect(result.providers.some((provider) => provider.instanceId === "codex")).toBe(true);
  });
  it("streams the provider list: every local v1 driver kind", async () => {
    const { port } = setup();
    await tick(5);
    const lists: ServerProviderEntry[][] = [];
    const stop = port.subscribe((l) => lists.push([...l] as ServerProviderEntry[]));
    await tick(5);
    const list = lists.at(-1)!;
    expect(new Set(list.map((e) => e.driver))).toEqual(new Set(LOCAL_KINDS));
    expect(list.find((e) => e.instanceId === "codex")!.probe).toMatchObject({ installed: true, version: "0.167.0", auth: { status: "authenticated" } });
    expect(list.find((e) => e.instanceId === "muse")!.probe).toMatchObject({ installed: false, status: "error" });
    stop();
  });

  it("refresh resolves with the list the host sends after it", async () => {
    const { port, providers } = setup();
    await tick(5);
    providers.entries[0]!.probe = { ...providers.entries[0]!.probe, version: "0.168.0" };
    const r = await port.call("server.refreshProviders", { instanceId: "codex" }) as { providers: ServerProviderEntry[] };
    expect(r.providers.find((e) => e.instanceId === "codex")!.probe.version).toBe("0.168.0");
  });

  // v1 apps/server/src/ws.ts:2164-2170 (916b5ccc1b2): the picker's modelCatalogOnly refresh never reaches a driver's
  // refreshModels; only an explicit refreshModels (Settings' Refresh) reloads model catalogs.
  it("a picker refresh (modelCatalogOnly) sends no refreshModels; a Settings refresh (refreshModels) does", async () => {
    const { port, fake } = setup();
    await tick(5);
    const refreshes = () => fake.received.filter((f) => (f as { type?: string }).type === "refresh_providers") as Array<Record<string, unknown>>;
    await port.call("server.refreshProviders", { modelCatalogOnly: true });
    expect(refreshes().at(-1)).toMatchObject({ type: "refresh_providers" });
    expect(refreshes().at(-1)).not.toHaveProperty("refreshModels");
    await port.call("server.refreshProviders", { instanceId: "antigravity", refreshModels: true });
    expect(refreshes().at(-1)).toMatchObject({ type: "refresh_providers", instanceId: "antigravity", refreshModels: true });
  });

  // v1 server.listAcpRegistrySessions -> list_acp_registry_sessions; the page comes back from command_result.acpSessions.
  it("lists an ACP registry instance's sessions page by page and passes an unsupported agent's refusal through", async () => {
    const { port, fake } = setup();
    await tick(5);
    const first = await port.call("server.listAcpRegistrySessions", { instanceId: "acp-kimi-code", projectId: "project-1" }) as
      { sessions: Array<{ sessionId: string }>; nextCursor: string | null; canLoad: boolean };
    expect(fake.received.at(-1)).toMatchObject({ type: "list_acp_registry_sessions", instanceId: "acp-kimi-code", projectId: "project-1" });
    expect(fake.received.at(-1)).not.toHaveProperty("cursor");
    expect(first.sessions.map((s) => s.sessionId)).toEqual(["demo-1", "demo-2"]);
    expect(first.canLoad).toBe(true);
    const second = await port.call("server.listAcpRegistrySessions", { instanceId: "acp-kimi-code", projectId: "project-1", cursor: first.nextCursor }) as
      { sessions: Array<{ sessionId: string }>; nextCursor: string | null };
    expect(fake.received.at(-1)).toMatchObject({ type: "list_acp_registry_sessions", cursor: "demo-page-2" });
    expect(second).toMatchObject({ sessions: [{ sessionId: "demo-3" }], nextCursor: null });
    await expect(port.call("server.listAcpRegistrySessions", { instanceId: "acp-kilo", projectId: "project-1" }))
      .rejects.toThrow("This ACP agent does not list its sessions.");
  });

  it("searches and prepares registry agents, then adds one as an instance", async () => {
    const { port, fake } = setup();
    await tick(5);
    const found = await port.call("server.searchAcpRegistry", { query: "ki" }) as { agents: Array<{ id: string }> };
    expect(found.agents.map((a) => a.id)).toEqual(["kimi-code", "kilo", "kiro"]);
    const prepared = await port.call("server.prepareAcpRegistryAgent", { agentId: "kiro" });
    expect(prepared).toEqual({ agentId: "kiro", version: "3.6.2", distribution: "binary", prepared: true });
    await port.call("goat2.setProviderInstance", { instanceId: "acp-kiro", driver: "acpRegistry", acpAgentId: "kiro", enabled: true, displayName: "Kiro CLI" });
    expect(fake.received.at(-1)).toMatchObject({ type: "set_provider_instance", instanceId: "acp-kiro", acpAgentId: "kiro", enabled: true });
    const r = await port.call("server.refreshProviders", {}) as { providers: ServerProviderEntry[] };
    expect(r.providers.find((e) => e.instanceId === "acp-kiro")).toMatchObject({ driver: "acpRegistry", acpAgentId: "kiro", probe: { version: "3.6.2" } });
  });

  it("sign-in: start returns the AuthRequired URL, the watch stream follows the flow to success", async () => {
    const { port, providers } = setup();
    await tick(5);
    const seen: ProviderAuthState[] = [];
    const stop = port.watch("providerAuth.subscribe", { instanceId: "antigravity" }, (v) => seen.push(v as ProviderAuthState));
    await tick(5);
    expect(seen.at(-1)!.phase).toBe("idle");
    const started = await port.call("providerAuth.start", { instanceId: "antigravity" }) as ProviderAuthState;
    expect(started).toMatchObject({ phase: "waiting", authorizationUrl: "https://accounts.google.com/o/oauth2/v2/auth?client_id=antigravity-demo" });
    await tick(5);
    expect(seen.at(-1)!.phase).toBe("waiting");
    providers.completeAuth("antigravity");
    await tick(5);
    expect(seen.at(-1)!.phase).toBe("succeeded");
    stop();
  });

  it("install: start, progress through v1's phases, the probe reports the CLI", async () => {
    const { port } = setup();
    await tick(5);
    const phases: string[] = [];
    const stop = port.watch("providerInstall.subscribe", { instanceId: "grok" }, (v) => phases.push((v as ProviderInstallState).phase));
    const started = await port.call("providerInstall.start", { instanceId: "grok" }) as ProviderInstallState;
    expect(started.phase).toBe("downloading");
    await tick(40);
    expect(phases).toContain("verifying");
    expect(phases.at(-1)).toBe("succeeded");
    const r = await port.call("server.refreshProviders", { instanceId: "grok" }) as { providers: ServerProviderEntry[] };
    expect(r.providers.find((e) => e.instanceId === "grok")!.probe).toMatchObject({ installed: true, cli: "present" });
    stop();
  });

  it("passes host refusals through with a sentence", async () => {
    const { port } = setup();
    await tick(5);
    await expect(port.call("providerAuth.complete", { instanceId: "nope", flowId: "f", callbackUrl: "http://localhost:1455/cb?code=c&state=s" }))
      .rejects.toThrow("No provider instance nope.");
    await expect(port.call("providerAuth.start", { instanceId: "nope" })).rejects.toThrow("No provider instance nope.");
  });

  it("a scene without a provider world: empty list, commands refused as unavailable", async () => {
    const { port } = setup({ providers: false });
    await tick(5);
    const lists: unknown[][] = [];
    port.subscribe((l) => lists.push([...l]));
    await tick(5);
    expect(lists.at(-1)).toEqual([]);
    await expect(port.call("server.searchAcpRegistry", { query: "" })).rejects.toThrow(/does not serve search_acp_registry/);
  });

  it("set_provider_instance with empty config / environment takes the normal path (serde treats empty as absent)", async () => {
    const { client, providers } = setup();
    await tick(5);
    const r = await client.command({ type: "set_provider_instance", instanceId: "grok", driver: "grok", enabled: true, config: {}, environment: [] });
    expect(r.ok).toBe(true);
    expect(providers.entries.find((e) => e.instanceId === "grok")!.enabled).toBe(true);
    const refused = await client.command({ type: "set_provider_instance", instanceId: "grok", driver: "grok", enabled: true, config: { homePath: "/tmp/x" } });
    expect(refused.error?.reason).toBe("not_available");
  });

  it("a host without the providers module refuses the subscription: the port reports why", async () => {
    const { fake, port } = setup({ providers: false });
    await tick(5);
    const sub = fake.received.find((f) => (f as { type: string }).type === "subscribe_providers") as unknown as { subId: string };
    const seen: string[] = [];
    port.onRefused((m) => seen.push(m));
    (fake as unknown as { emit(f: unknown): void }).emit({ type: "error", subId: sub.subId, code: "not_available", message: "this host build has no providers module" });
    await tick(5);
    expect(seen).toEqual(["this host build has no providers module"]);
  });

  it("offline: calls fail with the connection sentence", async () => {
    const { port } = setup({ connect: "never" });
    await expect(port.call("server.searchAcpRegistry", { query: "" })).rejects.toThrow("Not connected to the host.");
  });
});

describe("hostProviderPort: refresh correlation and cleanup (reviews 1 and 2)", () => {
  class SilentRefresh extends FakeProviders {
    /** A host that answers refresh_providers without sending a providers frame. */
    override run(body: { type: string } & Record<string, unknown>) {
      return body.type === "refresh_providers" ? { ok: true as const, value: {} } : super.run(body);
    }
  }
  const make = (providers: FakeProviders) => {
    const fake = new FakeHost({ ...demoWorld(), providers }, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    return { fake, client, port: hostProviderPort(client) };
  };

  it("a refresh whose list never comes is an error, not the old list", async () => {
    const { port } = make(new SilentRefresh(demoProviderEntries(AT), undefined, { now: () => AT }));
    await tick(5);
    await expect(port.call("server.refreshProviders", {})).rejects.toThrow("The host did not send its provider list for the refresh.");
  });

  it("a frame that arrives after the result never answers the refresh", async () => {
    class LateList extends FakeProviders {
      /** Answers first, then sends a list: the reverse of the wire's order. */
      override run(body: { type: string } & Record<string, unknown>) {
        if (body.type !== "refresh_providers") return super.run(body);
        setTimeout(() => super.run(body), 0); // a later socket message
        return { ok: true as const, value: {} };
      }
    }
    const { port } = make(new LateList(demoProviderEntries(AT), undefined, { now: () => AT }));
    await tick(5); // first list delivered
    await expect(port.call("server.refreshProviders", {})).rejects.toThrow(/did not send its provider list/);
  });

  it("another change landing during a refresh: the refresh still resolves with its own, newest list", async () => {
    class Busy extends FakeProviders {
      /** Another change's frame goes out after the request, then the refresh's own frame, then the result. */
      override run(body: { type: string } & Record<string, unknown>) {
        if (body.type !== "refresh_providers") return super.run(body);
        const grok = this.entries.find((e) => e.instanceId === "grok")!;
        grok.probe = { ...grok.probe, message: "other change" };
        super.run({ type: "refresh_providers", instanceId: "grok" });
        this.entries[0]!.probe = { ...this.entries[0]!.probe, version: "0.169.0" };
        return super.run(body);
      }
    }
    const { port } = make(new Busy(demoProviderEntries(AT), undefined, { now: () => AT }));
    const frames: ServerProviderEntry[][] = [];
    port.subscribe((l) => frames.push(l as ServerProviderEntry[]));
    await tick(5);
    const before = frames.length;
    const r = await port.call("server.refreshProviders", { instanceId: "codex" }) as { providers: ServerProviderEntry[] };
    expect(frames.length - before).toBe(2);
    expect(r.providers).toBe(frames.at(-1));
    expect(r.providers.find((e) => e.instanceId === "codex")!.probe.version).toBe("0.169.0");
  });

  it("other commands resolve from their result without waiting for a list", async () => {
    class NoList extends FakeProviders { override onList() { return () => {}; } }
    const { port } = make(new NoList(demoProviderEntries(AT), undefined, { now: () => AT }));
    await tick(5);
    const found = await port.call("server.searchAcpRegistry", { query: "qwen" }) as { agents: Array<{ id: string }> };
    expect(found.agents.map((a) => a.id)).toEqual(["qwen-code"]);
  });

  it("dispose ends the one providers subscription", async () => {
    const { port, fake } = make(new FakeProviders(demoProviderEntries(AT), undefined, { now: () => AT }));
    await tick(5);
    const subs = fake.received.filter((f) => (f as { type: string }).type === "subscribe_providers");
    expect(subs).toHaveLength(1);
    port.dispose();
    expect(fake.received.at(-1)).toEqual({ type: "unsubscribe", subId: (subs[0] as unknown as { subId: string }).subId });
  });

  it("dispose settles calls still in flight at once, and later calls are refused", async () => {
    const { port } = make(new FakeProviders(demoProviderEntries(AT), undefined, { now: () => AT }));
    await tick(5);
    const refresh = port.call("server.refreshProviders", {});
    const search = port.call("server.searchAcpRegistry", { query: "ki" });
    port.dispose();
    await expect(refresh).rejects.toThrow("The provider connection was closed.");
    await expect(search).rejects.toThrow("The provider connection was closed.");
    await expect(port.call("server.refreshProviders", {})).rejects.toThrow("The provider connection was closed.");
    await tick(5); // the host's late results land on a disposed port without effect
  });
});

describe("fake host: an instance keeps its driver and agent (lane E's host rule)", () => {
  it("refuses a change of driver or registry agent on an existing instance and saves nothing", async () => {
    const { port } = setup();
    await tick(5);
    await expect(port.call("goat2.setProviderInstance", { instanceId: "acp-kimi-code", driver: "acpRegistry", acpAgentId: "kiro", enabled: true }))
      .rejects.toThrow("acp-kimi-code already runs agent kimi-code; it cannot become kiro");
    await expect(port.call("goat2.setProviderInstance", { instanceId: "grok", driver: "codex", enabled: true }))
      .rejects.toThrow("grok uses driver grok; it cannot change to codex");
    const r = await port.call("server.refreshProviders", {}) as { providers: ServerProviderEntry[] };
    expect(r.providers.find((e) => e.instanceId === "acp-kimi-code")).toMatchObject({ driver: "acpRegistry", acpAgentId: "kimi-code" });
    // The same agent still updates (switching a registry agent off keeps it).
    await port.call("goat2.setProviderInstance", { instanceId: "acp-kimi-code", driver: "acpRegistry", acpAgentId: "kimi-code", enabled: false, displayName: "Kimi Code" });
  });
});
describe("hostProviderPort: feed state and refusal recovery (P3-A usage ring)", () => {
  it("a list after a refusal clears it, so a listener added after recovery is not told the host refused", async () => {
    const { fake, port } = setup({ providers: false });
    await tick(5);
    const sub = fake.received.find((f) => (f as { type: string }).type === "subscribe_providers") as unknown as { subId: string };
    const emit = (f: unknown) => (fake as unknown as { emit(f: unknown): void }).emit(f);
    emit({ type: "error", subId: sub.subId, code: "not_available", message: "no module" });
    await tick(5);
    const early: string[] = [];
    port.onRefused((m) => early.push(m));
    expect(early).toEqual(["no module"]);
    emit({ type: "providers", subId: sub.subId, providers: [] });
    await tick(5);
    const late: string[] = [];
    port.onRefused((m) => late.push(m));
    expect(late).toEqual([]);
    const states: string[] = [];
    port.watchState((s) => states.push(s.status));
    expect(states).toEqual(["live"]);
  });

  it("dispose ends the state stream with one disposed snapshot; a later listener gets that snapshot only", async () => {
    const { port } = setup();
    await tick(5);
    const states: string[] = [];
    port.watchState((s) => states.push(s.status));
    port.dispose();
    expect(states.at(-1)).toBe("disposed");
    const after: string[] = [];
    const off = port.watchState((s) => after.push(s.status));
    expect(after).toEqual(["disposed"]);
    off();
  });
});
describe("hostProviderPort: several ports on one client (review on 766a0529)", () => {
  it("a port made after a list arrived gets that list without throwing, and both ports keep working", async () => {
    const { client, port } = setup();
    await tick(5);
    const seenA: number[] = [];
    port.subscribe((l) => seenA.push(l.length));
    await tick(5);
    const second = hostProviderPort(client);
    const seenB: number[] = [];
    second.subscribe((l) => seenB.push(l.length));
    const states: string[] = [];
    second.watchState((s) => states.push(s.status));
    expect(seenB.length).toBeGreaterThan(0);
    expect(states.at(-1)).toBe("live");
    second.dispose();
    expect(seenA.length).toBeGreaterThan(0);
    port.dispose();
  });

  it("isolates a throwing subscriber so remaining subscribers still receive provider updates", async () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const { port } = setup();
      const seen: number[] = [];
      const stopBad = port.subscribe(() => {
        throw new Error("boom in subscriber");
      });
      const stopGood = port.subscribe((list) => {
        seen.push(list.length);
      });
      await tick(10);
      expect(seen.length).toBeGreaterThan(0);
      expect(seen.at(-1)).toBeGreaterThan(0);
      expect(warnSpy).toHaveBeenCalled();
      stopBad();
      stopGood();
      port.dispose();
    } finally {
      warnSpy.mockRestore();
    }
  });
});

describe("delete_provider_instance (W3-1)", () => {
  it("deletes extra accounts and ACP agents, emits updated list, and refuses built-in defaults", async () => {
    const { fake, port } = setup();
    await tick(5);
    let latest: ServerProviderEntry[] = [];
    port.subscribe((list) => { latest = list as ServerProviderEntry[]; });
    await tick(5);
    expect(latest.some((e) => e.instanceId === "codex-2")).toBe(true);
    await port.call("goat2.deleteProviderInstance", { instanceId: "codex-2" });
    expect(fake.received.at(-1)).toMatchObject({ type: "delete_provider_instance", instanceId: "codex-2" });
    await tick(5);
    expect(latest.some((e) => e.instanceId === "codex-2")).toBe(false);
    await expect(port.call("goat2.deleteProviderInstance", { instanceId: "codex" }))
      .rejects.toThrow("The built-in codex provider cannot be deleted");
    await expect(port.call("goat2.deleteProviderInstance", { instanceId: "codex-2" }))
      .rejects.toThrow("No provider instance codex-2.");
    // P1-2: Re-adding the deleted instance id restores it visibly in the provider list.
    await port.call("goat2.setProviderInstance", { instanceId: "codex-2", driver: "codex", enabled: true, displayName: "Account 2" });
    await tick(5);
    expect(latest.find((e) => e.instanceId === "codex-2")).toMatchObject({ enabled: true, displayName: "Account 2" });
    port.dispose();
  });
});

describe("provider CLI lifecycle methods (U-28)", () => {
  // v1 server.updateProvider -> update_provider; it resolves with v1's ServerProviderUpdatedPayload (the list now) and the
  // update's progress follows on the providers feed, as an install's does.
  it("updates an installed CLI with update_provider and resolves with the provider list", async () => {
    const { port, fake } = setup();
    await tick(5);
    const r = await port.call("server.updateProvider", { provider: "codex", instanceId: "codex" }) as { providers: ServerProviderEntry[] };
    expect(fake.received.at(-1)).toMatchObject({ type: "update_provider", instanceId: "codex" });
    expect(r.providers.some((e) => e.instanceId === "codex")).toBe(true);
    await tick(5);
    const latest: ServerProviderEntry[] = [];
    port.subscribe((l) => { latest.splice(0, latest.length, ...(l as ServerProviderEntry[])); })();
    expect(latest.find((e) => e.instanceId === "codex")!.install?.operationId).toMatch(/^install-/);
    port.dispose();
  });

  // v1 ServerProviderUpdateInput: without instanceId the driver's default instance (id = driver) is updated; a pinned
  // targetVersion is refused before anything is sent (the vendor installer always takes the latest release).
  it("updates the driver's default instance without an instanceId and refuses a pinned version", async () => {
    const { port, fake } = setup();
    await tick(5);
    await port.call("server.updateProvider", { provider: "codex" });
    expect(fake.received.at(-1)).toMatchObject({ type: "update_provider", instanceId: "codex" });
    const sent = fake.received.length;
    await expect(port.call("server.updateProvider", { provider: "codex", targetVersion: "0.160.0" }))
      .rejects.toThrow("GOAT updates a provider's CLI to its latest release; it cannot install a chosen version.");
    expect(fake.received.length).toBe(sent);
    port.dispose();
  });

  it("removes only a CLI the host installed itself (install.canRemove) and resolves with its install state", async () => {
    const { port, fake, providers } = setup();
    await tick(5);
    await expect(port.call("providerInstall.remove", { instanceId: "codex" })).rejects.toThrow("GOAT did not install this CLI");
    const codex = providers.entries.find((e) => e.instanceId === "codex")!;
    codex.install = { driver: "codex", operationId: null, phase: "idle", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: "0.167.0", source: "managed", canRemove: true, message: null };
    const state = await port.call("providerInstall.remove", { instanceId: "codex" }) as ProviderInstallState;
    expect(fake.received.at(-1)).toMatchObject({ type: "provider_install_remove", instanceId: "codex" });
    expect(state).toMatchObject({ driver: "codex", phase: "idle", canRemove: false });
    port.dispose();
  });

  // v1 providerAuth.complete -> provider_auth_complete: the address the browser came back to, for the running flow.
  it("finishes a waiting browser sign-in with the pasted address", async () => {
    const { port, fake } = setup();
    await tick(5);
    const started = await port.call("providerAuth.start", { instanceId: "grok" }) as ProviderAuthState;
    const callbackUrl = "http://localhost:1455/auth/callback?code=c1&state=s1";
    const state = await port.call("providerAuth.complete", { instanceId: "grok", flowId: started.flowId, callbackUrl }) as ProviderAuthState;
    expect(fake.received.at(-1)).toMatchObject({ type: "provider_auth_complete", instanceId: "grok", flowId: started.flowId, callbackUrl });
    expect(state).toMatchObject({ instanceId: "grok", phase: "verifying", flowId: started.flowId });
    await expect(port.call("providerAuth.complete", { instanceId: "grok", flowId: "other-flow", callbackUrl })).rejects.toThrow("No running sign-in flow other-flow");
    port.dispose();
  });

  // v1 server.uninstallAcpRegistryManagedBinary -> uninstall_acp_registry_managed_binary: { agentId, removed }.
  it("asks the host to uninstall a registry agent's binary and resolves with whether it was removed", async () => {
    const { port, fake, providers } = setup();
    await tick(5);
    const used = providers.entries.find((e) => e.driver === "acpRegistry" && e.acpAgentId)!.acpAgentId!;
    expect(await port.call("server.uninstallAcpRegistryManagedBinary", { agentId: used })).toEqual({ agentId: used, removed: false });
    expect(fake.received.at(-1)).toMatchObject({ type: "uninstall_acp_registry_managed_binary", agentId: used });
    expect(await port.call("server.uninstallAcpRegistryManagedBinary", { agentId: "unused-agent" })).toEqual({ agentId: "unused-agent", removed: true });
    port.dispose();
  });
});
