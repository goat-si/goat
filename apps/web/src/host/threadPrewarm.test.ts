import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import { prewarmSidebarThread } from "./threadPrewarm.ts";
import type { HostClient } from "./client.ts";

interface FakeClient {
  readonly client: HostClient;
  readonly watched: string[];
  readonly stopped: string[];
  markCaughtUp(key: string): void;
}

function createFakeClient(initialCaughtUp: readonly string[] = []): FakeClient {
  const listeners = new Set<() => void>();
  const threads: Record<string, { readonly caughtUp: boolean }> = {};
  for (const id of initialCaughtUp) {
    threads[id] = { caughtUp: true };
  }
  const watched: string[] = [];
  const stopped: string[] = [];

  const client = {
    getSnapshot: () => ({
      connection: "open",
      state: { threads },
    }),
    watchThread: (key: string) => {
      watched.push(key);
      return () => {
        stopped.push(key);
      };
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  } as unknown as HostClient;

  return {
    client,
    watched,
    stopped,
    markCaughtUp(key: string) {
      threads[key] = { caughtUp: true };
      for (const listener of listeners) listener();
    },
  };
}

describe("prewarmSidebarThread", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    noteIdleReclaimCandidate("window-hidden");
  });

  afterEach(() => {
    noteIdleReclaimCandidate("window-hidden");
    vi.useRealTimers();
  });

  it("watches a cold thread until caughtUp and then releases immediately", () => {
    const fake = createFakeClient(["t-already"]);
    prewarmSidebarThread(fake.client, "t-already");
    expect(fake.watched).toEqual([]);

    prewarmSidebarThread(fake.client, "t-cold");
    expect(fake.watched).toEqual(["t-cold"]);
    expect(fake.stopped).toEqual([]);

    fake.markCaughtUp("t-cold");
    expect(fake.stopped).toEqual(["t-cold"]);
  });

  it("bounds speculative watch to one thread at a time and stops on idle reclaim", () => {
    const fake = createFakeClient();
    prewarmSidebarThread(fake.client, "t-first");
    expect(fake.watched).toEqual(["t-first"]);

    prewarmSidebarThread(fake.client, "t-second");
    expect(fake.stopped).toEqual(["t-first"]);
    expect(fake.watched).toEqual(["t-first", "t-second"]);

    noteIdleReclaimCandidate("window-hidden");
    expect(fake.stopped).toEqual(["t-first", "t-second"]);
  });
});

it("does not deduplicate another host's same-id thread", () => {
  const a = createFakeClient();
  const b = createFakeClient();
  try {
    prewarmSidebarThread(a.client, "overlap");
    prewarmSidebarThread(b.client, "overlap");
    expect(b.watched).toEqual(["overlap"]);
    expect(a.stopped).toEqual(["overlap"]);
  } finally {
    noteIdleReclaimCandidate("window-hidden");
  }
});
