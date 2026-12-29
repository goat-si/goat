// @vitest-environment jsdom
// The composer's catalogs per thread and folder (composerSkillCatalogFeed.ts, computerUseTargetsFeed.ts): a person opens
// hundreds of threads in a day, most of them in a worktree of their own, and each catalog is a full list.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComposerSkillCatalog, ComputerUseTargets } from "@goat2/client";
import type { HostClient } from "./host/client.ts";
import {
  __resetComposerSkillCatalogFeedForTests,
  composerSkillCatalogFeedForTest,
  ensureComposerSkillCatalogLoaded,
} from "./composerSkillCatalogFeed.ts";
import {
  __resetComputerUseTargetsFeedForTests,
  computerUseTargetsFeedForTest,
  ensureComputerUseTargetsLoaded,
} from "./computerUseTargetsFeed.ts";
import { MAX_IDLE_STORES } from "./lib/keyedStores.ts";

const OPENED = 40;

/** A host that answers both catalogs, and counts what still listens to it. */
function catalogHost() {
  const listeners = new Set<() => void>();
  const watchers = new Set<(enabled: boolean) => void>();
  const watch = (cb: (enabled: boolean) => void) => {
    watchers.add(cb);
    cb(true);
    return () => { watchers.delete(cb); };
  };
  const catalog = (cwd: string): ComposerSkillCatalog => ({ cwd, skills: [{ name: "skill of " + cwd, source: "agents", path: cwd }] });
  const targets = (threadId: string): ComputerUseTargets => ({ status: "available", apps: [{ bundleId: threadId, name: threadId, running: true }] });
  const listComposerSkills = vi.fn(async (input: { cwd?: string; threadId?: string }) => ({ ok: true as const, value: catalog(input.cwd ?? input.threadId ?? "") }));
  const listComputerUseTargets = vi.fn(async (input: { threadId?: string }) => ({ ok: true as const, value: targets(input.threadId ?? "") }));
  const client = {
    getSnapshot: () => ({ connection: "open" }),
    subscribe: (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
    watchComposerSkillsCapability: watch,
    watchComputerUseTargetsCapability: watch,
    listComposerSkills,
    listComputerUseTargets,
  } as unknown as HostClient;
  return { client, listeners, watchers, listComposerSkills, listComputerUseTargets };
}

afterEach(() => {
  __resetComposerSkillCatalogFeedForTests();
  __resetComputerUseTargetsFeedForTests();
});

const feeds = [
  {
    name: "skills by folder",
    load: (client: HostClient, n: number) => ensureComposerSkillCatalogLoaded(client, "/worktrees/w" + n),
    feed: (client: HostClient, n: number) => composerSkillCatalogFeedForTest(client, "/worktrees/w" + n),
    held: (client: HostClient, n: number) => composerSkillCatalogFeedForTest(client, "/worktrees/w" + n)?.getSnapshot().catalog != null,
    calls: "listComposerSkills",
  },
  {
    name: "computer use targets by thread",
    load: (client: HostClient, n: number) => ensureComputerUseTargetsLoaded(client, "thread-" + n),
    feed: (client: HostClient, n: number) => computerUseTargetsFeedForTest(client, "thread-" + n),
    held: (client: HostClient, n: number) => computerUseTargetsFeedForTest(client, "thread-" + n)?.getSnapshot().targets != null,
    calls: "listComputerUseTargets",
  },
] as const;

describe.each(feeds)("$name", ({ load, feed, held, calls }) => {
  const heldCount = (client: HostClient) => Array.from({ length: OPENED }, (_, n) => held(client, n)).filter(Boolean).length;

  it("keeps only the lists used last once nobody shows them, and stops listening to the host for the rest", async () => {
    const host = catalogHost();
    for (let n = 0; n < OPENED; n++) {
      await load(host.client, n);
      const stop = feed(host.client, n)!.subscribe(() => {});
      stop();
    }
    expect(heldCount(host.client)).toBeLessThanOrEqual(MAX_IDLE_STORES);
    expect(held(host.client, OPENED - 1)).toBe(true);
    expect(host.listeners.size).toBe(0);
    expect(host.watchers.size).toBe(0);
  });

  it("lets go of the host for a list that was loaded without a reader", async () => {
    const host = catalogHost();
    for (let n = 0; n < OPENED; n++) await load(host.client, n);
    expect(heldCount(host.client)).toBeLessThanOrEqual(MAX_IDLE_STORES);
    expect(host.listeners.size).toBeLessThanOrEqual(MAX_IDLE_STORES);
    expect(host.watchers.size).toBeLessThanOrEqual(MAX_IDLE_STORES);
  });

  it("never drops a list something shows, however many others are opened", async () => {
    const host = catalogHost();
    await load(host.client, 0);
    const shown = feed(host.client, 0)!;
    const stop = shown.subscribe(() => {});
    for (let n = 1; n < OPENED; n++) await load(host.client, n);
    expect(feed(host.client, 0)).toBe(shown);
    expect(held(host.client, 0)).toBe(true);
    stop();
  });

  it("reads a dropped list again when its thread is opened again", async () => {
    const host = catalogHost();
    for (let n = 0; n < OPENED; n++) await load(host.client, n);
    const before = host[calls].mock.calls.length;
    expect(held(host.client, 0)).toBe(false);
    await load(host.client, 0);
    expect(host[calls].mock.calls.length).toBe(before + 1);
    expect(held(host.client, 0)).toBe(true);
  });
});
