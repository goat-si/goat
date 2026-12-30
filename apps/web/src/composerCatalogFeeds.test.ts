// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type SkillSourceKind, DEFAULT_FAKE_DESKTOP_APPS, parseComputerUseTargets } from "@goat2/client";
import { LATCH_DECAY_PER_DAY } from "./composer/mentionRanking.ts";
import {
  __resetMentionUsageStoreForTests,
  getAllMentionUsage,
  flushMentionUsageWrites,
  getMentionUsage,
  recordMentionPick,
  subscribeMentionUsageStore,
} from "./composer/mentionUsageStore.ts";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type {
  ClientFrame,
  CommandError,
  CommandValue,
  DesktopAppEntry,
  DesktopAppsListing,
  GlobalSkillEntry,
  HostFrame,
} from "./host/wire.ts";
import {
  __resetComposerSkillCatalogFeedForTests,
  COMPOSER_SKILL_CATALOG_TTL_MS,
  ensureComposerSkillCatalogLoaded,
  useComposerSkillCatalogFeed,
} from "./composerSkillCatalogFeed.ts";
import {
  __resetComputerUseTargetsFeedForTests,
  COMPUTER_USE_TARGETS_TTL_MS,
  ensureComputerUseTargetsLoaded,
  useComputerUseTargetsFeed,
} from "./computerUseTargetsFeed.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface ForwardCommandFrame {
  readonly type: string;
  readonly reqId: string;
  readonly cwd?: string;
  readonly threadId?: string;
  readonly includeBuiltIn?: boolean;
}

type CommandReply = {
  readonly ok: (value: Record<string, unknown>) => void;
  readonly fail: (error: CommandError) => void;
};

class ReconnectableCatalogTransport implements Transport {
  state: ConnectionState;
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  readonly sent: ForwardCommandFrame[] = [];

  private readonly onCommand: (frame: ForwardCommandFrame, reply: CommandReply) => void;

  constructor(
    initial: ConnectionState,
    onCommand: (frame: ForwardCommandFrame, reply: CommandReply) => void,
  ) {
    this.state = initial;
    this.onCommand = onCommand;
  }

  send(frame: ClientFrame): void {
    const raw = frame as unknown as ForwardCommandFrame & { readonly subId?: string };
    this.sent.push(raw);
    if (raw.type === "subscribe_host_status" && raw.subId) {
      this.emit({
        type: "host_status",
        subId: raw.subId,
        pressure: { level: "ok", since: "2026-12-01T12:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
        disk: { level: "ok", since: "2026-12-01T12:00:00Z", availableBytes: 0, totalBytes: 0 },
        admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        desktopApps: true,
      } as unknown as HostFrame);
      return;
    }
    this.onCommand(raw, {
      ok: (value) => this.emit({ type: "command_result", reqId: raw.reqId, ok: true, value: value as unknown as CommandValue }),
      fail: (error) => this.emit({ type: "command_result", reqId: raw.reqId, ok: false, error }),
    });
  }

  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => this.stateCbs.delete(cb);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => this.frameCbs.delete(cb);
  }
  close(): void { this.setState("closed"); }
  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
}

const cleanups: Array<() => void> = [];

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function makeClient(transport: Transport, demo: string | null = "test"): HostClient {
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo });
  cleanups.push(() => client.close());
  return client;
}

function makeSkill(name: string, source: SkillSourceKind = "workspace"): GlobalSkillEntry {
  const wireSource = source === "builtIn" ? "builtin" : source;
  return { name, path: `.agents/skills/${name}/SKILL.md`, scope: wireSource, enabled: true, source: wireSource, slug: name };
}

function skillsInventory(skills: GlobalSkillEntry[]): Record<string, unknown> {
  return { globalSkills: { globalSkillsDir: "/data/skills", skills } };
}

function desktopApp(id: string, name: string, running: boolean, patch: Record<string, unknown> = {}): DesktopAppEntry {
  return { id, name, bundleId: id, running, frontmost: false, installed: true, alwaysAllowed: false, ...patch } as DesktopAppEntry;
}

function desktopApps(apps: DesktopAppEntry[], patch: Partial<DesktopAppsListing> = {}): Record<string, unknown> {
  return { desktopApps: { platform: "macos", computerUseEnabled: true, windowTitlesAvailable: true, apps, ...patch } };
}

function failError(code: string, reason: string, message: string): CommandError {
  return { code, reason, message } as unknown as CommandError;
}

function sentOf(transport: ReconnectableCatalogTransport, type: string): ForwardCommandFrame[] {
  return transport.sent.filter((f) => f.type === type);
}

function mountFeed<T>(useFeed: () => T) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let latest!: T;
  function Harness() {
    latest = useFeed();
    return null;
  }
  act(() => root.render(createElement(Harness)));
  cleanups.push(() => act(() => root.unmount()));
  return { getSnapshot: () => latest };
}

async function createFakeCatalogClient() {
  const host = new FakeHost(demoWorld());
  host.enableComposerCatalogScene();
  const client = makeClient(host);
  cleanups.push(() => host.close());
  if (host.state !== "open") {
    await new Promise<void>((resolve) => {
      const unsub = host.onState((state) => {
        if (state === "open") { unsub(); resolve(); }
      });
    });
  }
  return { host, client };
}

afterEach(() => {
  while (cleanups.length) cleanups.pop()?.();
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
  __resetMentionUsageStoreForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("composerSkillCatalogFeed", () => {
  it("caches per client+cwd for 30s TTL and refreshes once TTL expires", async () => {
    expect(COMPOSER_SKILL_CATALOG_TTL_MS).toBe(30_000);
    let nowMs = 1_000;
    const now = () => nowMs;
    let version = 1;

    const transportA = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") {
        reply.ok(skillsInventory([makeSkill(`skill-${frame.cwd ?? ""}-v${version}`, "workspace")]));
      }
    });
    const transportB = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") reply.ok(skillsInventory([makeSkill("client-b-skill", "goat")]));
    });

    const clientA = makeClient(transportA);
    const clientB = makeClient(transportB);
    const feedA1 = mountFeed(() => useComposerSkillCatalogFeed(clientA, "/repo-a"));
    const feedA2 = mountFeed(() => useComposerSkillCatalogFeed(clientA, "/repo-b"));
    const feedB1 = mountFeed(() => useComposerSkillCatalogFeed(clientB, "/repo-a"));

    await act(async () => { await ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now }); });
    expect(sentOf(transportA, "rescan_global_skills")).toHaveLength(1);
    expect(sentOf(transportA, "rescan_global_skills")[0]).toMatchObject({ cwd: "/repo-a", includeBuiltIn: true });
    expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v1"]);
    expect(feedA1.getSnapshot()).toMatchObject({ fetchedAt: 1_000, supported: true, error: null });

    // Within 30s TTL: does not re-fetch for same client+cwd.
    nowMs = 30_999;
    expect(ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now })).toBeNull();
    expect(sentOf(transportA, "rescan_global_skills")).toHaveLength(1);

    // Different cwd on same client fetches independently.
    await act(async () => { await ensureComposerSkillCatalogLoaded(clientA, "/repo-b", { now }); });
    expect(sentOf(transportA, "rescan_global_skills")).toHaveLength(2);
    expect(feedA2.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-b-v1"]);
    expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v1"]);

    // Different client with same cwd fetches independently.
    await act(async () => { await ensureComposerSkillCatalogLoaded(clientB, "/repo-a", { now }); });
    expect(sentOf(transportB, "rescan_global_skills")).toHaveLength(1);
    expect(feedB1.getSnapshot().skills.map((s) => s.name)).toEqual(["client-b-skill"]);

    // At exactly 30s elapsed: TTL expired, triggers refresh.
    version = 2;
    nowMs = 31_000;
    await act(async () => { await ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now }); });
    expect(sentOf(transportA, "rescan_global_skills")).toHaveLength(3);
    expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v2"]);
    expect(feedA1.getSnapshot().fetchedAt).toBe(31_000);
  });

  it.each([
    ["not_available", "not_available", "Composer skills catalog is not available on this host."],
    ["unknown_command", "invalid_request", "unknown variant `rescan_global_skills`"],
  ])("falls back gracefully with supported=false on %s error", async (code, reason, message) => {
    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") reply.fail(failError(code, reason, message));
    });
    const client = makeClient(transport);
    const feed = mountFeed(() => useComposerSkillCatalogFeed(client, "/repo"));

    await act(async () => { await ensureComposerSkillCatalogLoaded(client, "/repo"); });
    expect(feed.getSnapshot()).toMatchObject({ supported: false, error: null, skills: [], loading: false });
    expect(ensureComposerSkillCatalogLoaded(client, "/repo")).toBeNull();
    expect(sentOf(transport, "rescan_global_skills")).toHaveLength(1);
  });

  it("resets unsupported state and TTL cache after disconnect and reconnect", async () => {
    let nowMs = 5_000;
    const now = () => nowMs;
    let phase: "older-host" | "upgraded-v1" | "upgraded-v2" = "older-host";

    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type !== "rescan_global_skills") return;
      if (phase === "older-host") {
        reply.fail(failError("not_available", "not_available", "Older host does not support rescan_global_skills."));
        return;
      }
      reply.ok(skillsInventory([makeSkill(phase === "upgraded-v1" ? "post-reconnect-v1" : "post-reconnect-v2", "goat")]));
    });

    const client = makeClient(transport);
    const feed = mountFeed(() => useComposerSkillCatalogFeed(client, "/repo"));
    const setConn = async (state: ConnectionState) => {
      act(() => transport.setState(state));
      await flushMicrotasks();
    };

    await act(async () => { await ensureComposerSkillCatalogLoaded(client, "/repo", { now }); });
    expect(feed.getSnapshot().supported).toBe(false);
    expect(ensureComposerSkillCatalogLoaded(client, "/repo", { now })).toBeNull();

    // Disconnect then reconnect to an upgraded host: supported resets to true and retries succeed.
    phase = "upgraded-v1";
    await setConn("closed");
    await setConn("open");
    expect(feed.getSnapshot()).toMatchObject({ supported: true, fetchedAt: null });

    await act(async () => { await ensureComposerSkillCatalogLoaded(client, "/repo", { now }); });
    expect(feed.getSnapshot()).toMatchObject({ supported: true, fetchedAt: 5_000 });
    expect(feed.getSnapshot().skills.map((s) => s.name)).toEqual(["post-reconnect-v1"]);

    // Within 30s TTL, another reconnect clears fetchedAt so next ensureLoaded refreshes.
    phase = "upgraded-v2";
    nowMs = 6_000;
    await setConn("connecting");
    expect(feed.getSnapshot().fetchedAt).toBeNull();
    await setConn("open");

    await act(async () => { await ensureComposerSkillCatalogLoaded(client, "/repo", { now }); });
    expect(feed.getSnapshot().skills.map((s) => s.name)).toEqual(["post-reconnect-v2"]);
    expect(feed.getSnapshot().fetchedAt).toBe(6_000);
  });
});

describe("computerUseTargetsFeed", () => {
  it("caches per client+threadId for 5s TTL and refreshes on expiry", async () => {
    expect(COMPUTER_USE_TARGETS_TTL_MS).toBe(5_000);
    let nowMs = 10_000;
    const now = () => nowMs;
    let version = 1;

    const transportA = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") {
        const tid = frame.threadId ?? "none";
        reply.ok(desktopApps([desktopApp(`com.example.${tid}.v${version}`, `App ${tid} v${version}`, true)]));
      }
    });
    const transportB = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") reply.ok(desktopApps([desktopApp("com.example.clientB", "Client B App", true)]));
    });

    const clientA = makeClient(transportA);
    const clientB = makeClient(transportB);
    const feedA1 = mountFeed(() => useComputerUseTargetsFeed(clientA, "thread-1"));
    const feedA2 = mountFeed(() => useComputerUseTargetsFeed(clientA, "thread-2"));
    const feedB1 = mountFeed(() => useComputerUseTargetsFeed(clientB, "thread-1"));

    await act(async () => { await ensureComputerUseTargetsLoaded(clientA, "thread-1", { now }); });
    expect(sentOf(transportA, "list_desktop_apps")).toHaveLength(1);
    expect(feedA1.getSnapshot()).toMatchObject({ status: "available", fetchedAt: 10_000 });
    expect(feedA1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-1.v1"]);

    nowMs = 14_999;
    expect(ensureComputerUseTargetsLoaded(clientA, "thread-1", { now })).toBeNull();
    expect(sentOf(transportA, "list_desktop_apps")).toHaveLength(1);

    await act(async () => { await ensureComputerUseTargetsLoaded(clientA, "thread-2", { now }); });
    expect(sentOf(transportA, "list_desktop_apps")).toHaveLength(2);
    expect(feedA2.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-2.v1"]);

    await act(async () => { await ensureComputerUseTargetsLoaded(clientB, "thread-1", { now }); });
    expect(sentOf(transportB, "list_desktop_apps")).toHaveLength(1);
    expect(feedB1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.clientB"]);

    version = 2;
    nowMs = 15_000;
    await act(async () => { await ensureComputerUseTargetsLoaded(clientA, "thread-1", { now }); });
    expect(sentOf(transportA, "list_desktop_apps")).toHaveLength(3);
    expect(feedA1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-1.v2"]);
    expect(feedA1.getSnapshot().fetchedAt).toBe(15_000);
  });

  it("falls back gracefully with supported=false when older host returns not_available", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") {
        reply.fail(failError("not_available", "not_available", "Computer use targets are not available on this host."));
      }
    });
    const client = makeClient(transport);
    const feed = mountFeed(() => useComputerUseTargetsFeed(client, "thread-1"));

    await act(async () => { await ensureComputerUseTargetsLoaded(client, "thread-1"); });
    expect(feed.getSnapshot()).toMatchObject({ supported: false, targets: null, apps: [], status: null, loading: false });
    expect(ensureComputerUseTargetsLoaded(client, "thread-1")).toBeNull();
    expect(sentOf(transport, "list_desktop_apps")).toHaveLength(1);
  });

  it("propagates unavailable status along with reason and settingsAction", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") {
        reply.ok(desktopApps([], { unavailableReason: "permissions_needed", windowTitlesAvailable: false }));
      }
    });
    const client = makeClient(transport);
    const feed = mountFeed(() => useComputerUseTargetsFeed(client, "thread-9"));

    await act(async () => { await ensureComputerUseTargetsLoaded(client, "thread-9"); });
    const expectedReason = "Computer use needs Accessibility and Screen Recording permission.";
    expect(feed.getSnapshot()).toMatchObject({
      supported: true,
      status: "unavailable",
      reason: expectedReason,
      settingsAction: "permissions_needed",
      apps: [],
      targets: { status: "unavailable", reason: expectedReason, settingsAction: "permissions_needed", apps: [] },
    });
  });
});

describe("HostClient + FakeHost catalog RPC integration", () => {
  it("serves rich default composer skills across all sources and supports null older-host fallback", async () => {
    const { host, client } = await createFakeCatalogClient();
    const answer = await client.listComposerSkills({ cwd: "/workspace/goat2" });
    expect(answer.ok).toBe(true);
    if (!answer.ok) return;

    expect(answer.value.cwd).toBe("/workspace/goat2");
    const byName = new Map(answer.value.skills.map((s) => [s.name, s]));
    expect(byName.get("cxc-loop")?.source).toBe("antigravity");
    expect(byName.get("aside-jun")?.source).toBe("codex");
    expect(byName.get("goat-discipline")?.source).toBe("builtIn");

    const sources = new Set(answer.value.skills.map((s) => s.source));
    expect([...sources]).toEqual(
      expect.arrayContaining(["workspace", "goat", "antigravity", "codex", "claude", "agents", "builtIn"]),
    );

    // Without a thread or workspace the host lists no workspace skills.
    const unscoped = await client.listComposerSkills({});
    expect(unscoped.ok).toBe(true);
    if (!unscoped.ok) return;
    expect(unscoped.value.skills.some((s) => s.source === "workspace")).toBe(false);
    expect(unscoped.value.skills.some((s) => s.source === "antigravity")).toBe(true);

    // A host before multi-root listing still answers with its goat skills only.
    host.setComposerSkills(null);
    const legacy = await client.listComposerSkills({ cwd: "/workspace/goat2" });
    expect(legacy.ok).toBe(true);
    if (!legacy.ok) return;
    expect(legacy.value.skills.every((s) => s.source === "goat")).toBe(true);
  });

  it("serves rich default computer use targets and propagates unavailable overrides", async () => {
    const { host, client } = await createFakeCatalogClient();
    const answer = await client.listComputerUseTargets({ threadId: "t-demo" });
    expect(answer.ok).toBe(true);
    if (!answer.ok) return;

    expect(answer.value.status).toBe("available");
    const byBundle = new Map(answer.value.apps.map((a) => [a.bundleId, a]));

    const vscode = byBundle.get("com.microsoft.VSCode");
    expect(vscode).toMatchObject({ name: "Visual Studio Code", running: true, frontmostBeforeGoat: true });
    expect(vscode?.windows?.[0]).toEqual({ windowId: "101", title: "goat2 — mentionRanking.ts" });
    expect(byBundle.get("com.vscodium")).toMatchObject({ name: "VSCodium", running: false });

    const chrome = byBundle.get("com.google.Chrome");
    expect(chrome).toMatchObject({
      name: "Google Chrome",
      running: true,
      lastUsedAt: Date.parse("2026-12-01T09:30:00Z"),
    });
    expect((chrome?.windows?.length ?? 0) > 0).toBe(true);
    expect(byBundle.get("org.chromium.Chromium")).toMatchObject({ name: "Chromium", running: false });
    expect(byBundle.get("com.apple.Notes")?.name).toBe("메모");
    expect(byBundle.get("com.apple.Notes")?.aliases).toContain("Notes");

    // Computer Use switched off on the host becomes the unavailable notice.
    host.enableDesktopAppsScene({ ...DEFAULT_FAKE_DESKTOP_APPS, computerUseEnabled: false, apps: [] });
    const unavailable = await client.listComputerUseTargets({ threadId: "t-demo" });
    expect(unavailable.ok).toBe(true);
    if (!unavailable.ok) return;
    expect(unavailable.value).toEqual({
      status: "unavailable",
      reason: "Computer use is off. Turn it on in Settings to mention apps.",
      settingsAction: "computer_use_disabled",
      apps: [],
    });

    // A host without list_desktop_apps refuses it.
    host.disableDesktopAppsScene();
    const unsupported = await client.listComputerUseTargets({ threadId: "t-demo" });
    expect(unsupported.ok).toBe(false);
    if (unsupported.ok) return;
    expect(unsupported.unsupported).toBe(true);
    expect(unsupported.error?.reason).toBe("not_available");
  });

  it("preserves bundlePath and iconUrl on CuApp from list_desktop_apps and serves native_app_icon_url via FakeHost", async () => {
    const parsed = parseComputerUseTargets(
      desktopApps([
        desktopApp("com.apple.Safari", "Safari", true, {
          path: "/Applications/Safari.app",
          iconUrl: "/api/assets/abc123/native-app-icon.png",
          frontmost: true,
        }),
        desktopApp("com.apple.Notes", "Notes", false, {
          path: "/System/Applications/Notes.app",
          iconDataUrl: "data:image/png;base64,iVBORw0KGgo=",
        }),
      ]),
    );
    expect(parsed?.status).toBe("available");
    expect(parsed?.apps[0]).toMatchObject({ bundlePath: "/Applications/Safari.app", iconUrl: "/api/assets/abc123/native-app-icon.png" });
    expect(parsed?.apps[1]).toMatchObject({ bundlePath: "/System/Applications/Notes.app", iconUrl: "data:image/png;base64,iVBORw0KGgo=" });

    const { client } = await createFakeCatalogClient();
    const okRes = await client.command({ type: "native_app_icon_url", app: { _tag: "bundle-id", bundleId: "com.apple.Notes" } });
    expect(okRes.ok).toBe(true);
    if (okRes.ok) {
      const assetUrl = (okRes.value as { assetUrl?: { relativeUrl?: string } } | undefined)?.assetUrl;
      expect(assetUrl?.relativeUrl).toMatch(/^data:image\/png;base64,/);
    }

    const pathRes = await client.command({ type: "native_app_icon_url", app: { _tag: "app-path", path: "/Applications/Google Chrome.app" } });
    expect(pathRes.ok).toBe(true);

    const badRes = await client.command({ type: "native_app_icon_url", app: { _tag: "app-path", path: "/Applications/../etc/passwd.app" } });
    expect(badRes.ok).toBe(false);
  });
});

describe("mentionUsageStore", () => {
  const STORAGE_KEY = "goat2.composer.mentionUsage.v1";

  it("persists picks to localStorage, tracks frecency timestamps, and updates query latches with u = min(10, 0.9 * u + 1)", () => {
    const listener = vi.fn();
    cleanups.push(subscribeMentionUsageStore(listener));

    const t0 = 1_700_000_000_000;
    const t1 = t0 + 1_000;
    const t2 = t0 + 2_000;
    const twoDaysLater = t2 + 2 * 86_400_000;

    recordMentionPick("skill:cxc-loop", "  CXC  ", t0);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(getMentionUsage("skill:cxc-loop")).toMatchObject({
      pickTimestamps: [t0],
      lastUsedAt: t0,
      latches: { cxc: { u: 1, updatedAt: t0 } },
    });

    flushMentionUsageWrites();
    const persisted = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
    expect(persisted["skill:cxc-loop"]).toMatchObject({
      pickTimestamps: [t0],
      latches: { cxc: { u: 1, updatedAt: t0 } },
    });

    // Pick 2 (same day): u = 0.9 * decayed(1) + 1 ≈ 1.9
    const expectedU2 = Math.min(10, 0.9 * Math.pow(LATCH_DECAY_PER_DAY, (t1 - t0) / 86_400_000) + 1);
    recordMentionPick("skill:cxc-loop", "cxc", t1);
    const after2 = getMentionUsage("skill:cxc-loop");
    expect(after2).toMatchObject({ pickTimestamps: [t0, t1], lastUsedAt: t1 });
    expect(after2?.latches?.cxc?.u).toBeCloseTo(expectedU2, 10);
    expect(after2?.latches?.cxc?.u).toBeCloseTo(1.9, 5);

    // Exact same timestamp picks verify pure 0.9 * u + 1 progression.
    for (const [expected, precision] of [[1, 12], [1.9, 12], [2.71, 12]] as const) {
      recordMentionPick("skill:cxc-loop", "exact", t2);
      expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBeCloseTo(expected, precision);
    }

    // Pick after 2 days decays existing latch before applying 0.9 * decayed_u + 1.
    const prevExactU = getMentionUsage("skill:cxc-loop")?.latches?.exact?.u ?? 0;
    const expectedDecayedU = Math.min(10, 0.9 * (prevExactU * Math.pow(LATCH_DECAY_PER_DAY, 2)) + 1);
    recordMentionPick("skill:cxc-loop", "exact", twoDaysLater);
    expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBeCloseTo(expectedDecayedU, 10);

    // Repeated picks saturate at u <= 10.
    for (let i = 0; i < 300; i += 1) recordMentionPick("app:com.microsoft.VSCode", "vsc", twoDaysLater);
    const saturated = getMentionUsage("app:com.microsoft.VSCode")?.latches?.vsc?.u ?? 0;
    expect(saturated).toBeLessThanOrEqual(10);
    expect(saturated).toBeCloseTo(10, 10);
  });

  it("resets cleanly via __resetMentionUsageStoreForTests", () => {
    const now = 1_700_000_000_000;
    recordMentionPick("skill:cxc-loop", "cxc", now);
    recordMentionPick("app:com.google.Chrome", "chr", now);
    expect(Object.keys(getAllMentionUsage())).toHaveLength(2);
    flushMentionUsageWrites();
    expect(window.localStorage.getItem(STORAGE_KEY)).not.toBeNull();

    const listener = vi.fn();
    cleanups.push(subscribeMentionUsageStore(listener));
    __resetMentionUsageStoreForTests();

    expect(listener).toHaveBeenCalledTimes(1);
    expect(getMentionUsage("skill:cxc-loop")).toBeUndefined();
    expect(getMentionUsage("app:com.google.Chrome")).toBeUndefined();
    expect(getAllMentionUsage()).toEqual({});
    expect(window.localStorage.getItem(STORAGE_KEY)).toBeNull();
  });

  it("settles listComposerSkills and listComputerUseTargets immediately as unsupported on unscoped bad_frame", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame) => {
      if (frame.type === "rescan_global_skills" || frame.type === "list_desktop_apps") {
        // Mirrors crates/goat2-host/src/ws/mod.rs:721 unscoped bad_frame error without reqId.
        transport.emit({ type: "error", code: "bad_frame", message: "unknown client frame" } as unknown as HostFrame);
      }
    });
    const client = makeClient(transport, null);

    const skillsAnswer = await client.listComposerSkills({ cwd: "/repo" });
    expect(skillsAnswer.ok).toBe(false);
    if (!skillsAnswer.ok) expect(skillsAnswer.unsupported).toBe(true);

    const cuaAnswer = await client.listComputerUseTargets({ threadId: "t-1" });
    expect(cuaAnswer.ok).toBe(false);
    if (!cuaAnswer.ok) expect(cuaAnswer.unsupported).toBe(true);
  });
});
