// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SkillSourceKind } from "./composer/composerCatalogTypes.ts";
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
import { DEFAULT_FAKE_DESKTOP_APPS, parseComputerUseTargets } from "./host/composerCatalogRpc.ts";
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
  type ComposerSkillCatalogFeedSnapshot,
} from "./composerSkillCatalogFeed.ts";
import {
  __resetComputerUseTargetsFeedForTests,
  COMPUTER_USE_TARGETS_TTL_MS,
  ensureComputerUseTargetsLoaded,
  useComputerUseTargetsFeed,
  type ComputerUseTargetsFeedSnapshot,
} from "./computerUseTargetsFeed.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface ForwardCommandFrame {
  readonly type: string;
  readonly reqId: string;
  readonly cwd?: string;
  readonly threadId?: string;
  readonly includeBuiltIn?: boolean;
}

class ReconnectableCatalogTransport implements Transport {
  state: ConnectionState;
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  readonly sent: ForwardCommandFrame[] = [];
  private readonly onCommand: (
    frame: ForwardCommandFrame,
    reply: {
      readonly ok: (value: Record<string, unknown>) => void;
      readonly fail: (error: CommandError) => void;
    },
  ) => void;

  constructor(
    initial: ConnectionState,
    onCommand: (
      frame: ForwardCommandFrame,
      reply: {
        readonly ok: (value: Record<string, unknown>) => void;
        readonly fail: (error: CommandError) => void;
      },
    ) => void,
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
      ok: (value) => {
        this.emit({
          type: "command_result",
          reqId: raw.reqId,
          ok: true,
          value: value as unknown as CommandValue,
        });
      },
      fail: (error) => {
        this.emit({
          type: "command_result",
          reqId: raw.reqId,
          ok: false,
          error,
        });
      },
    });
  }

  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  close(): void {
    this.setState("closed");
  }

  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }

  emit(frame: HostFrame): void {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
}

async function flushFrame(ms = 25): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function makeClient(transport: Transport): HostClient {
  return new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
}

/** One wire `GlobalSkillEntry` as goat2-host lists it from a skill root. */
function makeSkill(name: string, source: SkillSourceKind = "workspace"): GlobalSkillEntry {
  const wireSource = source === "builtIn" ? "builtin" : source;
  return {
    name,
    path: `.agents/skills/${name}/SKILL.md`,
    scope: wireSource,
    enabled: true,
    source: wireSource,
    slug: name,
  };
}

/** A `rescan_global_skills` command value. */
function skillsInventory(skills: GlobalSkillEntry[]): Record<string, unknown> {
  return { globalSkills: { globalSkillsDir: "/data/skills", skills } };
}

function desktopApp(id: string, name: string, running: boolean): DesktopAppEntry {
  return { id, name, bundleId: id, running, frontmost: false, installed: true, alwaysAllowed: false };
}

/** A `list_desktop_apps` command value. */
function desktopApps(apps: DesktopAppEntry[], patch: Partial<DesktopAppsListing> = {}): Record<string, unknown> {
  return {
    desktopApps: { platform: "macos", computerUseEnabled: true, windowTitlesAvailable: true, apps, ...patch },
  };
}

function mountSkillFeed(client: HostClient, cwd: string | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let latest!: ComposerSkillCatalogFeedSnapshot;

  function Harness() {
    latest = useComposerSkillCatalogFeed(client, cwd);
    return null;
  }

  act(() => {
    root.render(createElement(Harness));
  });

  return {
    getSnapshot: () => latest,
    unmount: () => {
      act(() => {
        root.unmount();
      });
    },
  };
}

function mountTargetsFeed(client: HostClient, threadId: string | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let latest!: ComputerUseTargetsFeedSnapshot;

  function Harness() {
    latest = useComputerUseTargetsFeed(client, threadId);
    return null;
  }

  act(() => {
    root.render(createElement(Harness));
  });

  return {
    getSnapshot: () => latest,
    unmount: () => {
      act(() => {
        root.unmount();
      });
    },
  };
}

afterEach(() => {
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
        const cwd = frame.cwd ?? "";
        reply.ok(skillsInventory([makeSkill(`skill-${cwd}-v${version}`, "workspace")]));
      }
    });
    const transportB = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") {
        reply.ok(skillsInventory([makeSkill("client-b-skill", "goat")]));
      }
    });

    const clientA = makeClient(transportA);
    const clientB = makeClient(transportB);
    const feedA1 = mountSkillFeed(clientA, "/repo-a");
    const feedA2 = mountSkillFeed(clientA, "/repo-b");
    const feedB1 = mountSkillFeed(clientB, "/repo-a");

    try {
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(1);
      // The read is scoped to the workspace and asks for built-ins (send-path precedence).
      expect(transportA.sent.find((f) => f.type === "rescan_global_skills")).toMatchObject({
        cwd: "/repo-a",
        includeBuiltIn: true,
      });
      expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v1"]);
      expect(feedA1.getSnapshot().fetchedAt).toBe(1_000);
      expect(feedA1.getSnapshot().supported).toBe(true);
      expect(feedA1.getSnapshot().error).toBeNull();

      // Within 30s TTL: does not re-fetch for same client+cwd.
      nowMs = 30_999;
      const withinTtl = ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now });
      expect(withinTtl).toBeNull();
      expect(transportA.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(1);

      // Different cwd on same client fetches independently.
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(clientA, "/repo-b", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(2);
      expect(feedA2.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-b-v1"]);
      expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v1"]);

      // Different client with same cwd fetches independently.
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(clientB, "/repo-a", { now });
      });
      expect(transportB.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(1);
      expect(feedB1.getSnapshot().skills.map((s) => s.name)).toEqual(["client-b-skill"]);

      // At exactly 30s elapsed: TTL expired, triggers refresh.
      version = 2;
      nowMs = 31_000;
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(clientA, "/repo-a", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(3);
      expect(feedA1.getSnapshot().skills.map((s) => s.name)).toEqual(["skill-/repo-a-v2"]);
      expect(feedA1.getSnapshot().fetchedAt).toBe(31_000);
    } finally {
      feedA1.unmount();
      feedA2.unmount();
      feedB1.unmount();
      clientA.close();
      clientB.close();
    }
  });

  it("falls back gracefully with supported=false on not_available and unknown command errors", async () => {
    const notAvailableTransport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") {
        reply.fail({
          code: "not_available",
          reason: "not_available",
          message: "Composer skills catalog is not available on this host.",
        } as unknown as CommandError);
      }
    });
    const unknownCmdTransport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "rescan_global_skills") {
        reply.fail({
          code: "unknown_command",
          reason: "invalid_request",
          message: "unknown variant `rescan_global_skills`",
        } as unknown as CommandError);
      }
    });

    const client1 = makeClient(notAvailableTransport);
    const client2 = makeClient(unknownCmdTransport);
    const feed1 = mountSkillFeed(client1, "/repo");
    const feed2 = mountSkillFeed(client2, "/repo");

    try {
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(client1, "/repo");
        await ensureComposerSkillCatalogLoaded(client2, "/repo");
      });

      expect(feed1.getSnapshot().supported).toBe(false);
      expect(feed1.getSnapshot().error).toBeNull();
      expect(feed1.getSnapshot().skills).toEqual([]);
      expect(feed1.getSnapshot().loading).toBe(false);

      expect(feed2.getSnapshot().supported).toBe(false);
      expect(feed2.getSnapshot().error).toBeNull();
      expect(feed2.getSnapshot().skills).toEqual([]);

      // Subsequent loads are skipped once marked unsupported.
      expect(ensureComposerSkillCatalogLoaded(client1, "/repo")).toBeNull();
      expect(ensureComposerSkillCatalogLoaded(client2, "/repo")).toBeNull();
      expect(notAvailableTransport.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(1);
      expect(unknownCmdTransport.sent.filter((f) => f.type === "rescan_global_skills")).toHaveLength(1);
    } finally {
      feed1.unmount();
      feed2.unmount();
      client1.close();
      client2.close();
    }
  });

  it("resets unsupported state and TTL cache after disconnect and reconnect", async () => {
    let nowMs = 5_000;
    const now = () => nowMs;
    let phase: "older-host" | "upgraded-v1" | "upgraded-v2" = "older-host";

    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type !== "rescan_global_skills") return;
      if (phase === "older-host") {
        reply.fail({
          code: "not_available",
          reason: "not_available",
          message: "Older host does not support rescan_global_skills.",
        } as unknown as CommandError);
        return;
      }
      reply.ok(
        skillsInventory([
          makeSkill(phase === "upgraded-v1" ? "post-reconnect-v1" : "post-reconnect-v2", "goat"),
        ]),
      );
    });

    const client = makeClient(transport);
    const feed = mountSkillFeed(client, "/repo");

    try {
      // Initial attempt against older host marks feed unsupported.
      await act(async () => {
        await ensureComposerSkillCatalogLoaded(client, "/repo", { now });
      });
      expect(feed.getSnapshot().supported).toBe(false);
      expect(ensureComposerSkillCatalogLoaded(client, "/repo", { now })).toBeNull();

      // Disconnect then reconnect to an upgraded host: supported resets to true and retries succeed.
      phase = "upgraded-v1";
      act(() => {
        transport.setState("closed");
      });
      await flushFrame();
      act(() => {
        transport.setState("open");
      });
      await flushFrame();

      expect(feed.getSnapshot().supported).toBe(true);
      expect(feed.getSnapshot().fetchedAt).toBeNull();

      await act(async () => {
        await ensureComposerSkillCatalogLoaded(client, "/repo", { now });
      });
      expect(feed.getSnapshot().supported).toBe(true);
      expect(feed.getSnapshot().skills.map((s) => s.name)).toEqual(["post-reconnect-v1"]);
      expect(feed.getSnapshot().fetchedAt).toBe(5_000);

      // Even within the 30s TTL window, another disconnect/reconnect clears fetchedAt so next ensureLoaded refreshes.
      phase = "upgraded-v2";
      nowMs = 6_000;
      act(() => {
        transport.setState("connecting");
      });
      await flushFrame();
      expect(feed.getSnapshot().fetchedAt).toBeNull();
      act(() => {
        transport.setState("open");
      });
      await flushFrame();

      await act(async () => {
        await ensureComposerSkillCatalogLoaded(client, "/repo", { now });
      });
      expect(feed.getSnapshot().skills.map((s) => s.name)).toEqual(["post-reconnect-v2"]);
      expect(feed.getSnapshot().fetchedAt).toBe(6_000);
    } finally {
      feed.unmount();
      client.close();
    }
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
      if (frame.type === "list_desktop_apps") {
        reply.ok(desktopApps([desktopApp("com.example.clientB", "Client B App", true)]));
      }
    });

    const clientA = makeClient(transportA);
    const clientB = makeClient(transportB);
    const feedA1 = mountTargetsFeed(clientA, "thread-1");
    const feedA2 = mountTargetsFeed(clientA, "thread-2");
    const feedB1 = mountTargetsFeed(clientB, "thread-1");

    try {
      await act(async () => {
        await ensureComputerUseTargetsLoaded(clientA, "thread-1", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(1);
      expect(feedA1.getSnapshot().status).toBe("available");
      expect(feedA1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-1.v1"]);
      expect(feedA1.getSnapshot().fetchedAt).toBe(10_000);

      // Within 5s TTL: cached.
      nowMs = 14_999;
      expect(ensureComputerUseTargetsLoaded(clientA, "thread-1", { now })).toBeNull();
      expect(transportA.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(1);

      // Different threadId on same client fetches independently.
      await act(async () => {
        await ensureComputerUseTargetsLoaded(clientA, "thread-2", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(2);
      expect(feedA2.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-2.v1"]);

      // Different client with same threadId fetches independently.
      await act(async () => {
        await ensureComputerUseTargetsLoaded(clientB, "thread-1", { now });
      });
      expect(transportB.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(1);
      expect(feedB1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.clientB"]);

      // At 5s elapsed: TTL expired, triggers refresh.
      version = 2;
      nowMs = 15_000;
      await act(async () => {
        await ensureComputerUseTargetsLoaded(clientA, "thread-1", { now });
      });
      expect(transportA.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(3);
      expect(feedA1.getSnapshot().apps.map((a) => a.bundleId)).toEqual(["com.example.thread-1.v2"]);
      expect(feedA1.getSnapshot().fetchedAt).toBe(15_000);
    } finally {
      feedA1.unmount();
      feedA2.unmount();
      feedB1.unmount();
      clientA.close();
      clientB.close();
    }
  });

  it("falls back gracefully with supported=false when older host returns not_available", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") {
        reply.fail({
          code: "not_available",
          reason: "not_available",
          message: "Computer use targets are not available on this host.",
        } as unknown as CommandError);
      }
    });

    const client = makeClient(transport);
    const feed = mountTargetsFeed(client, "thread-1");

    try {
      await act(async () => {
        await ensureComputerUseTargetsLoaded(client, "thread-1");
      });

      expect(feed.getSnapshot().supported).toBe(false);
      expect(feed.getSnapshot().targets).toBeNull();
      expect(feed.getSnapshot().apps).toEqual([]);
      expect(feed.getSnapshot().status).toBeNull();
      expect(feed.getSnapshot().loading).toBe(false);

      // Subsequent calls do not hit transport again while unsupported.
      expect(ensureComputerUseTargetsLoaded(client, "thread-1")).toBeNull();
      expect(transport.sent.filter((f) => f.type === "list_desktop_apps")).toHaveLength(1);
    } finally {
      feed.unmount();
      client.close();
    }
  });

  it("propagates unavailable status along with reason and settingsAction", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame, reply) => {
      if (frame.type === "list_desktop_apps") {
        reply.ok(desktopApps([], { unavailableReason: "permissions_needed", windowTitlesAvailable: false }));
      }
    });

    const client = makeClient(transport);
    const feed = mountTargetsFeed(client, "thread-9");

    try {
      await act(async () => {
        await ensureComputerUseTargetsLoaded(client, "thread-9");
      });

      const snap = feed.getSnapshot();
      expect(snap.supported).toBe(true);
      expect(snap.status).toBe("unavailable");
      expect(snap.reason).toBe("Computer use needs Accessibility and Screen Recording permission.");
      expect(snap.settingsAction).toBe("permissions_needed");
      expect(snap.apps).toEqual([]);
      expect(snap.targets).toEqual({
        status: "unavailable",
        reason: "Computer use needs Accessibility and Screen Recording permission.",
        settingsAction: "permissions_needed",
        apps: [],
      });
    } finally {
      feed.unmount();
      client.close();
    }
  });
});

describe("HostClient + FakeHost catalog RPC integration", () => {
  async function waitForOpen(host: FakeHost): Promise<void> {
    if (host.state === "open") return;
    await new Promise<void>((resolve) => {
      const unsub = host.onState((state) => {
        if (state === "open") {
          unsub();
          resolve();
        }
      });
    });
  }

  it("serves rich default composer skills across all sources and supports null older-host fallback", async () => {
    const host = new FakeHost(demoWorld());
    host.enableComposerCatalogScene();
    const client = makeClient(host);
    try {
      await waitForOpen(host);

      const answer = await client.listComposerSkills({ cwd: "/workspace/goat2" });
      expect(answer.ok).toBe(true);
      if (!answer.ok) return;

      expect(answer.value.cwd).toBe("/workspace/goat2");

      const byName = new Map(answer.value.skills.map((s) => [s.name, s]));
      const cxcLoop = byName.get("cxc-loop");
      expect(cxcLoop).toBeDefined();
      expect(cxcLoop?.source).toBe("antigravity");

      const asideJun = byName.get("aside-jun");
      expect(asideJun).toBeDefined();
      expect(asideJun?.source).toBe("codex");
      expect(byName.get("goat-discipline")?.source).toBe("builtIn");

      const sources = new Set(answer.value.skills.map((s) => s.source));
      expect(sources.has("workspace")).toBe(true);
      expect(sources.has("goat")).toBe(true);
      expect(sources.has("antigravity")).toBe(true);
      expect(sources.has("codex")).toBe(true);
      expect(sources.has("claude")).toBe(true);
      expect(sources.has("agents")).toBe(true);
      expect(sources.has("builtIn")).toBe(true);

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
    } finally {
      client.close();
      host.close();
    }
  });

  it("serves rich default computer use targets and propagates unavailable overrides", async () => {
    const host = new FakeHost(demoWorld());
    host.enableComposerCatalogScene();
    const client = makeClient(host);
    try {
      await waitForOpen(host);

      const answer = await client.listComputerUseTargets({ threadId: "t-demo" });
      expect(answer.ok).toBe(true);
      if (!answer.ok) return;

      expect(answer.value.status).toBe("available");

      const byBundle = new Map(answer.value.apps.map((a) => [a.bundleId, a]));

      const vscode = byBundle.get("com.microsoft.VSCode");
      expect(vscode?.windows?.[0]).toEqual({ windowId: "101", title: "goat2 — mentionRanking.ts" });
      expect(vscode?.name).toBe("Visual Studio Code");
      expect(vscode?.running).toBe(true);
      expect(vscode?.frontmostBeforeGoat).toBe(true);
      expect((vscode?.windows?.length ?? 0) > 0).toBe(true);

      const vscodium = byBundle.get("com.vscodium");
      expect(vscodium?.name).toBe("VSCodium");
      expect(vscodium?.running).toBe(false);

      const chrome = byBundle.get("com.google.Chrome");
      expect(chrome?.name).toBe("Google Chrome");
      expect(chrome?.running).toBe(true);
      expect(chrome?.lastUsedAt).toBe(Date.parse("2026-12-01T09:30:00Z"));
      expect((chrome?.windows?.length ?? 0) > 0).toBe(true);

      const chromium = byBundle.get("org.chromium.Chromium");
      expect(chromium?.name).toBe("Chromium");
      expect(chromium?.running).toBe(false);

      const notes = byBundle.get("com.apple.Notes");
      expect(notes?.name).toBe("메모");
      expect(notes?.aliases).toContain("Notes");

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
    } finally {
      client.close();
      host.close();
    }
  });

  it("preserves bundlePath and iconUrl on CuApp from list_desktop_apps and serves native_app_icon_url via FakeHost", async () => {
    const parsed = parseComputerUseTargets({
      desktopApps: {
        platform: "macos",
        computerUseEnabled: true,
        windowTitlesAvailable: true,
        apps: [
          {
            id: "com.apple.Safari",
            name: "Safari",
            bundleId: "com.apple.Safari",
            path: "/Applications/Safari.app",
            iconUrl: "/api/assets/abc123/native-app-icon.png",
            running: true,
            frontmost: true,
            installed: true,
            alwaysAllowed: false,
          },
          {
            id: "com.apple.Notes",
            name: "Notes",
            bundleId: "com.apple.Notes",
            path: "/System/Applications/Notes.app",
            iconDataUrl: "data:image/png;base64,iVBORw0KGgo=",
            running: false,
            frontmost: false,
            installed: true,
            alwaysAllowed: false,
          },
        ],
      },
    });
    expect(parsed?.status).toBe("available");
    expect(parsed?.apps[0]?.bundlePath).toBe("/Applications/Safari.app");
    expect(parsed?.apps[0]?.iconUrl).toBe("/api/assets/abc123/native-app-icon.png");
    expect(parsed?.apps[1]?.bundlePath).toBe("/System/Applications/Notes.app");
    expect(parsed?.apps[1]?.iconUrl).toBe("data:image/png;base64,iVBORw0KGgo=");

    const fake = new FakeHost(demoWorld());
    fake.enableComposerCatalogScene();
    const client = makeClient(fake);
    try {
      await waitForOpen(fake);
      const okRes = await client.command({
        type: "native_app_icon_url",
        app: { _tag: "bundle-id", bundleId: "com.apple.Notes" },
      });
      expect(okRes.ok).toBe(true);
      if (okRes.ok) {
        const assetUrl = (okRes.value as { assetUrl?: { relativeUrl?: string } } | undefined)?.assetUrl;
        expect(assetUrl?.relativeUrl).toMatch(/^data:image\/png;base64,/);
      }

      const pathRes = await client.command({
        type: "native_app_icon_url",
        app: { _tag: "app-path", path: "/Applications/Google Chrome.app" },
      });
      expect(pathRes.ok).toBe(true);

      const badRes = await client.command({
        type: "native_app_icon_url",
        app: { _tag: "app-path", path: "/Applications/../etc/passwd.app" },
      });
      expect(badRes.ok).toBe(false);
    } finally {
      client.close();
      fake.close();
    }
  });
});

describe("mentionUsageStore", () => {
  const STORAGE_KEY = "goat2.composer.mentionUsage.v1";

  it("persists picks to localStorage, tracks frecency timestamps, and updates query latches with u = min(10, 0.9 * u + 1)", () => {
    const listener = vi.fn();
    const unsub = subscribeMentionUsageStore(listener);

    try {
      const t0 = 1_700_000_000_000;
      const t1 = t0 + 1_000;
      const t2 = t0 + 2_000;
      const twoDaysLater = t2 + 2 * 86_400_000;

      // Pick 1: folded query "cxc" -> u = min(10, 0.9 * 0 + 1) = 1
      recordMentionPick("skill:cxc-loop", "  CXC  ", t0);
      expect(listener).toHaveBeenCalledTimes(1);

      const after1 = getMentionUsage("skill:cxc-loop");
      expect(after1?.pickTimestamps).toEqual([t0]);
      expect(after1?.lastUsedAt).toBe(t0);
      expect(after1?.latches?.cxc).toEqual({ u: 1, updatedAt: t0 });

      // Writes are deferred; flush before checking persistence.
      flushMentionUsageWrites();
      const persistedRaw = window.localStorage.getItem(STORAGE_KEY);
      expect(persistedRaw).not.toBeNull();
      const persisted = JSON.parse(persistedRaw ?? "{}") as Record<
        string,
        {
          pickTimestamps: number[];
          lastUsedAt: number;
          latches: Record<string, { u: number; updatedAt: number }>;
        }
      >;
      expect(persisted["skill:cxc-loop"]?.pickTimestamps).toEqual([t0]);
      expect(persisted["skill:cxc-loop"]?.latches?.cxc).toEqual({ u: 1, updatedAt: t0 });

      // Pick 2 (virtually same day): u = 0.9 * decayed(1) + 1 ≈ 1.9
      const expectedU2 = Math.min(
        10,
        0.9 * (1 * Math.pow(LATCH_DECAY_PER_DAY, (t1 - t0) / 86_400_000)) + 1,
      );
      recordMentionPick("skill:cxc-loop", "cxc", t1);
      const after2 = getMentionUsage("skill:cxc-loop");
      expect(after2?.pickTimestamps).toEqual([t0, t1]);
      expect(after2?.lastUsedAt).toBe(t1);
      expect(after2?.latches?.cxc?.u).toBeCloseTo(expectedU2, 10);
      expect(after2?.latches?.cxc?.u).toBeCloseTo(1.9, 5);

      // Pick 3 at exact same timestamp t2 (wait: decay from t1 to t2), then exact same timestamp pick for pure 0.9*u+1 check.
      recordMentionPick("skill:cxc-loop", "exact", t2);
      expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBe(1);
      recordMentionPick("skill:cxc-loop", "exact", t2);
      expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBeCloseTo(1.9, 12);
      recordMentionPick("skill:cxc-loop", "exact", t2);
      expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBeCloseTo(2.71, 12);

      // Pick after 2 days: decays existing latch before applying 0.9 * decayed_u + 1.
      const prevExactU = getMentionUsage("skill:cxc-loop")?.latches?.exact?.u ?? 0;
      const expectedDecayedU = Math.min(
        10,
        0.9 * (prevExactU * Math.pow(LATCH_DECAY_PER_DAY, 2)) + 1,
      );
      recordMentionPick("skill:cxc-loop", "exact", twoDaysLater);
      expect(getMentionUsage("skill:cxc-loop")?.latches?.exact?.u).toBeCloseTo(expectedDecayedU, 10);

      // Repeated picks saturate at u <= 10 (converges to 10 without exceeding cap).
      for (let i = 0; i < 300; i += 1) {
        recordMentionPick("app:com.microsoft.VSCode", "vsc", twoDaysLater);
      }
      const saturated = getMentionUsage("app:com.microsoft.VSCode")?.latches?.vsc?.u ?? 0;
      expect(saturated).toBeLessThanOrEqual(10);
      expect(saturated).toBeCloseTo(10, 10);
    } finally {
      unsub();
    }
  });

  it("resets cleanly via __resetMentionUsageStoreForTests", () => {
    const now = 1_700_000_000_000;
    recordMentionPick("skill:cxc-loop", "cxc", now);
    recordMentionPick("app:com.google.Chrome", "chr", now);

    expect(Object.keys(getAllMentionUsage())).toHaveLength(2);
    // Writes are deferred; flush before checking persistence.
    flushMentionUsageWrites();
    expect(window.localStorage.getItem(STORAGE_KEY)).not.toBeNull();

    const listener = vi.fn();
    const unsub = subscribeMentionUsageStore(listener);
    try {
      __resetMentionUsageStoreForTests();

      expect(listener).toHaveBeenCalledTimes(1);
      expect(getMentionUsage("skill:cxc-loop")).toBeUndefined();
      expect(getMentionUsage("app:com.google.Chrome")).toBeUndefined();
      expect(getAllMentionUsage()).toEqual({});
      expect(window.localStorage.getItem(STORAGE_KEY)).toBeNull();
    } finally {
      unsub();
    }
  });

  it("settles listComposerSkills and listComputerUseTargets immediately as unsupported on unscoped bad_frame", async () => {
    const transport = new ReconnectableCatalogTransport("open", (frame) => {
      if (frame.type === "rescan_global_skills" || frame.type === "list_desktop_apps") {
        // Mirrors crates/goat2-host/src/ws/mod.rs:721 unscoped bad_frame error without reqId.
        transport.emit({
          type: "error",
          code: "bad_frame",
          message: "unknown client frame",
        } as unknown as HostFrame);
      }
    });
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });

    const skillsAnswer = await client.listComposerSkills({ cwd: "/repo" });
    expect(skillsAnswer.ok).toBe(false);
    if (!skillsAnswer.ok) {
      expect(skillsAnswer.unsupported).toBe(true);
    }

    const cuaAnswer = await client.listComputerUseTargets({ threadId: "t-1" });
    expect(cuaAnswer.ok).toBe(false);
    if (!cuaAnswer.ok) {
      expect(cuaAnswer.unsupported).toBe(true);
    }
    client.close();
  });
});
