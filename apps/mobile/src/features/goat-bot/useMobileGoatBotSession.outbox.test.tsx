// @vitest-environment jsdom
import type { HostStatus } from "@goat2/client";
import { mobilePoolObserver, mobilePoolRoute, poolOwnerSnapshot } from "./mobilePoolOwner";
import "./useMobileGoatBotSession.testHarness";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import { conversation } from "./useMobileGoatBotSession.fixtures";
import * as botSessions from "./useMobileGoatBotSession";

const kept = vi.hoisted(() => ({
  files: new Map<string, ReadonlyArray<Record<string, unknown>>>(),
  cleared: [] as string[],
  saves: 0,
  firstSave: null as ReadonlyArray<Record<string, unknown>> | null,
  loadGate: null as Promise<void> | null,
  unreadable: new Set<string>(),
  failReads: 0,
}));
vi.mock("./goatBotOutboxStore", () => ({
  goatBotOutboxStore: {
    load: async (environmentId: string) => {
      if (kept.loadGate !== null) await kept.loadGate;
      if (kept.failReads > 0) {
        kept.failReads -= 1;
        throw new Error("busy");
      }
      if (kept.unreadable.has(environmentId)) throw new Error("locked");
      return kept.files.get(environmentId) ?? [];
    },
    save: async (environmentId: string, records: ReadonlyArray<Record<string, unknown>>) => {
      kept.saves += 1;
      kept.firstSave ??= records;
      kept.files.set(environmentId, records);
    },
    clear: async (environmentId: string) => {
      kept.cleared.push(environmentId);
      kept.files.delete(environmentId);
    },
  },
}));

beforeEach(() => {
  setupSession();
  kept.files.clear();
  kept.cleared = [];
  kept.saves = 0;
  kept.firstSave = null;
  kept.loadGate = null;
  kept.unreadable.clear();
  kept.failReads = 0;
});
afterEach(unmountSession);

it("withdraws a local retry row with a revoked sheet without discarding or resending it", async () => {
  const env = EnvironmentId.make("covered-outbox");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  kept.files.set(env, [{
    clientKey: "retry-later", text: "keep this draft", attachments: [],
    createdAt: "2026-12-13T00:00:00.000Z",
    bot: { environmentId: env, threadId: bot(env).threadId }, status: "failed",
  }]);
  view.ownSheet = { routeKey: "chat", coveringOwner: null };
  const showsRetry = () => view.session.rows.some((row) => row.kind === "user" && row.text === "keep this draft");
  try {
    await render();
    expect(showsRetry()).toBe(true);
    view.visible = false;
    view.ownSheet = { routeKey: "chat", coveringOwner: view.session.settingsOwnerId };
    await render();
    expect(showsRetry()).toBe(true);
    harness.historyError = { code: "access_denied" };
    await render();
    expect(showsRetry()).toBe(false);
    harness.historyError = null;
    await render();
    expect(showsRetry()).toBe(false);
    expect(kept.files.get(env)?.[0]?.clientKey).toBe("retry-later");
    expect(harness.run.mock.calls.some(([, , args]) => args.input?.intent === "message")).toBe(false);
  } finally {
    await botSessions.disposeMobileGoatBotEnvironment(env);
  }
});

it("sends a message kept across a restart by itself once the bot can take it, under its first key (H-36)", async () => {
  const env = EnvironmentId.make("outbox-env");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-1",
      text: "written offline",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "waiting",
    },
    {
      clientKey: "unknown-1",
      text: "was sending when the app stopped",
      attachments: [],
      createdAt: "2026-12-13T00:00:01.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  const sent: Array<Record<string, unknown>> = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(args.input);
      return { _tag: "Success", value: { inputId: "accepted-1", state: "accepted" } };
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await vi.waitFor(() => expect(sent.map((input) => input.text)).toEqual(["written offline"]));
  expect(JSON.stringify(sent[0])).toContain("kept-1");
  // The one whose outcome is unknown waits for the person: kept, never resent by itself.
  await vi.waitFor(() =>
    expect(kept.files.get(env)?.map((record) => [record.clientKey, record.status])).toEqual([
      ["unknown-1", "failed"],
    ]),
  );
  await botSessions.disposeMobileGoatBotEnvironment(env);
  expect(kept.cleared).toEqual([env]);
});

it("deletes a removed computer's kept messages even when it has no session", async () => {
  const env = EnvironmentId.make("never-opened");
  kept.files.set(env, []);
  await botSessions.disposeMobileGoatBotEnvironment(env);
  expect(kept.cleared).toEqual([env]);
});

it("a message typed while kept ones are still being read is saved together with them, never over them", async () => {
  const env = EnvironmentId.make("slow-read-env");
  const gate = Promise.withResolvers<void>();
  kept.loadGate = gate.promise;
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-2",
      text: "kept earlier",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  const sent: string[] = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(String(args.input.text));
      return new Promise(() => undefined);
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await act(async () => {
    expect(view.session.onSend("typed meanwhile")).toBe(true);
  });
  expect(kept.saves).toBe(0);
  expect(sent).toEqual([]);
  gate.resolve();
  await vi.waitFor(() => expect(sent).toEqual(["typed meanwhile"]));
  expect(kept.firstSave?.map((record) => record.text)).toEqual(["kept earlier", "typed meanwhile"]);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("after a read that failed once, saves a message typed offline once a read works (C-gate round 2)", async () => {
  const env = EnvironmentId.make("flaky-read-env");
  kept.failReads = 1;
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  kept.files.set(env, [
    {
      clientKey: "kept-3",
      text: "kept before the flaky read",
      attachments: [],
      createdAt: "2026-12-13T00:00:00.000Z",
      bot: { environmentId: env, threadId: bot(env).threadId },
      status: "failed",
    },
  ]);
  harness.run.mockImplementation(async (_registry, _command, args) =>
    args.input?.intent === "message"
      ? new Promise(() => undefined)
      : { _tag: "Success", value: bot(env) },
  );
  await render();
  await act(async () => {
    expect(view.session.onSend("typed after the failure")).toBe(true);
  });
  await vi.waitFor(
    () =>
      expect(kept.files.get(env)?.map((record) => record.text)).toEqual([
        "kept before the flaky read",
        "typed after the failure",
      ]),
    { timeout: 4_000 },
  );
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("writes nothing over kept messages it could not read, and still sends new ones", async () => {
  const env = EnvironmentId.make("unreadable-env");
  kept.unreadable.add(env);
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.items = [];
  const sent: string[] = [];
  harness.run.mockImplementation(async (_registry, _command, args) => {
    if (args.input?.intent === "message") {
      sent.push(String(args.input.text));
      return { _tag: "Success", value: { inputId: "accepted-2", state: "accepted" } };
    }
    return { _tag: "Success", value: bot(env) };
  });
  await render();
  await act(async () => {
    expect(view.session.onSend("new while unreadable")).toBe(true);
  });
  await vi.waitFor(() => expect(sent).toEqual(["new while unreadable"]));
  expect(kept.saves).toBe(0);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

const healthyStatus: HostStatus = {
  type: "host_status",
  subId: "status",
  pressure: { level: "ok", since: "now", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: "now", availableBytes: 100, totalBytes: 200 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

it.each(["confirm", "mismatch", "lost"] as const)(
  "shows the authorized Hub reply while status is pending without granting sends (%s)",
  async (outcome) => {
    const hub = EnvironmentId.make("early-" + outcome);
    const owner = {
      clusterId: "early", nodeId: hub, generation: "1", rosterRevision: "2",
      v: 1 as const, phase: "ready" as const, roster: { "origin/goat": "mapped-main" },
    };
    const observer = mobilePoolObserver(hub);
    observer.hello(hub);
    observer.apply();
    observer.status({ ...healthyStatus, poolOwner: owner });
    const status = Promise.withResolvers<unknown>();
    harness.environments = [environment(hub)];
    harness.poolRoute = { environmentId: hub, sourceId: hub, owner };
    view.main = { environmentId: hub, sessionThreadId: "bot", botId: "mapped-main", role: "main", state: "active" } as typeof view.main;
    harness.items = conversation({ environmentId: hub, threadId: "worker-1" }).slice(0, 2).map(({ item, ...row }) => ({
      ...row, item: { ...item, channel: undefined },
    }));
    harness.run.mockImplementation(() => status.promise);
    try {
      await render();
      expect(harness.run).toHaveBeenCalledTimes(1);
      expect(harness.itemReads[0]).toBe("bot");
      expect(view.session.rows).toContainEqual(expect.objectContaining({ kind: "bot", text: "Checking now." }));
      expect(view.session.sendThreadId).toBeNull();
      expect(view.session.onSend("premature")).toBe(false);
      expect(view.session.onAnswer("premature")).toBe(false);
      expect(kept.saves).toBe(0);
      if (outcome === "lost") {
        observer.close();
        harness.poolRoute = null;
        await render();
        expect(harness.itemReads.at(-1)).toBeNull();
      }
      await act(async () => status.resolve({ _tag: "Success", value: {
        bot: outcome === "mismatch" ? { ...bot(hub), threadId: "different" } : bot(hub),
      } }));
      expect(view.session.canSend).toBe(outcome === "confirm");
      expect(harness.itemReads.at(-1)).toBe(outcome === "confirm" ? "bot" : null);
      expect(harness.run).toHaveBeenCalledTimes(1);
    } finally {
      observer.close();
    }
  },
);

it.each(["main", "member"])("keeps a direct %s draft address and history without accepting input during a refresh", async (kind) => {
  const hub = EnvironmentId.make("refresh-hub-" + kind);
  const thread = kind === "member" ? "draft" : "bot";
  const owner = {
    clusterId: "fleet", generation: "2", rosterRevision: "7", nodeId: hub,
    v: 1 as const, phase: "ready" as const, roster: { "a/main": "mapped-main", "a/member": "scout" },
  };
  const observer = mobilePoolObserver(hub);
  observer.hello(hub);
  observer.apply();
  observer.status({ ...healthyStatus, poolOwner: owner });
  harness.environments = [environment(hub)];
  harness.poolRoute = mobilePoolRoute(harness.environments, environment(hub));
  view.main = { environmentId: hub, sessionThreadId: "bot", botId: "mapped-main", role: "main", state: "active" } as typeof view.main;
  if (kind === "member")
    view.member = { environmentId: hub, sessionThreadId: "draft", botId: "scout", role: "member", state: "active" } as typeof view.member;
  let current = true;
  const isCurrent = () => current;
  view.directRoster = { refreshing: false, isCurrent };
  harness.run.mockImplementation(async () => ({ _tag: "Success", value: { bot: bot(hub) } }));
  try {
    await render();
    const previous = view.session;
    expect(previous.canSend).toBe(true);
    expect(previous.threadId).toBe(thread);
    current = false;
    expect(previous.onSend("delayed submit")).toBe(false);
    expect(previous.onAnswer("delayed answer")).toBe(false);
    view.directRoster = { refreshing: true, isCurrent };
    await render();
    expect(view.session.threadId).toBe(thread);
    expect(view.session.sendThreadId).toBe(thread);
    expect(view.session.draftScope).toEqual(previous.draftScope);
    expect(view.session.canSend).toBe(false);
    expect(view.session.canType).toBe(true);
    expect(view.session.onSend("not yet")).toBe(false);
    expect(view.session.onAnswer("not yet")).toBe(false);
    expect(kept.saves).toBe(0);
    current = true;
    view.directRoster = { refreshing: false, isCurrent };
    await render();
    expect(previous.onSend("stale event")).toBe(false);
    expect(view.session.canSend).toBe(true);
    expect(view.session.threadId).toBe(thread);
    expect(harness.run).toHaveBeenCalledTimes(1);
    // An owned sheet keeps only this direct chat, including a named member's own address.
    view.ownSheet = { routeKey: "chat", coveringOwner: null };
    await render();
    const owner = view.session.settingsOwnerId;
    view.visible = false;
    view.ownSheet = { routeKey: "chat", coveringOwner: owner };
    await render();
    expect(harness.itemReads.at(-1)).toBe(thread);
    expect(view.session.canSend).toBe(false);
    current = false;
    await render();
    expect(harness.itemReads.at(-1)).toBeNull();
    current = true;
    await render();
    expect(harness.itemReads.at(-1)).toBeNull();
    expect(harness.run).toHaveBeenCalledTimes(1);
  } finally {
    observer.close();
  }
});

it("routes through the elected computer without changing the saved pick and fences every queued send", async () => {
  const secondary = EnvironmentId.make("paired-secondary");
  const hub = EnvironmentId.make("paired-hub");
  const expectedPoolOwner = { clusterId: "c", generation: "2", rosterRevision: "7", nodeId: hub };
  harness.environments = [environment(secondary), environment(hub)];
  harness.botRef = bot(secondary);
  const owner = {
    ...expectedPoolOwner, v: 1 as const, phase: "ready" as const, roster: { "origin/goat": "mapped-main" },
  };
  const observer = mobilePoolObserver(hub);
  observer.hello(hub);
  observer.apply();
  observer.status({ ...healthyStatus, poolOwner: owner });
  const source = mobilePoolObserver(secondary);
  source.hello(secondary);
  source.apply();
  source.status({ ...healthyStatus, poolOwner: owner, poolMain: { nodeId: hub, botId: "mapped-main" } });
  harness.poolRoute = mobilePoolRoute(harness.environments, environment(secondary));
  expect(harness.poolRoute).toMatchObject({ environmentId: hub, sourceId: secondary, owner, mainId: "mapped-main" });
  view.main = { environmentId: hub, sessionThreadId: "bot", botId: "mapped-main", role: "main", state: "active" } as typeof view.main;
  await render();
  expect(harness.run.mock.calls[0]?.[2]).toMatchObject({ environmentId: hub, input: { botId: "mapped-main" } });
  expect(view.session.historyEnvironmentId).toBe(hub);
  expect(harness.save).not.toHaveBeenCalled();
  await act(async () => { expect(view.session.onSend("to the Hub")).toBe(true); });
  expect(kept.firstSave?.[0]).toMatchObject({ expectedPoolOwner });
  expect(harness.run.mock.calls.at(-1)?.[2]).toMatchObject({ environmentId: hub, input: { expectedPoolOwner, text: "to the Hub" } });
  const stale = view.session.onSend;
  harness.poolRoute = null;
  await render();
  expect(view.session.canSend).toBe(false);
  expect(view.session.historyEnvironmentId).toBeNull();
  expect(stale("too late")).toBe(false);
  source.close();
  observer.close();
});

it("cannot ensure a stale local bot while the owner or its roster is unresolved", async () => {
  const id = EnvironmentId.make("preparing-hub");
  harness.environments = [environment(id)];
  harness.botRef = bot(id);
  harness.poolRoute = null;
  await render();
  expect(harness.run).not.toHaveBeenCalled();
  expect(view.session.sendEnvironmentId).toBeNull();
  expect(view.session.onSend("still waiting")).toBe(false);
});

it("does not rebind a held send when the same Hub returns at a later generation", async () => {
  const hub = EnvironmentId.make("returning-hub");
  const gate = Promise.withResolvers<void>();
  kept.loadGate = gate.promise;
  const observer = mobilePoolObserver(hub);
  observer.hello(hub);
  observer.apply();
  const update = (generation: string) => {
    const owner = {
      clusterId: "cluster", generation, rosterRevision: "9", nodeId: hub,
      v: 1 as const, phase: "ready" as const, roster: { "origin/goat": "goat" },
    };
    observer.status({ ...healthyStatus, poolOwner: owner });
    harness.poolRoute = { environmentId: hub, sourceId: hub, owner };
  };
  harness.environments = [environment(hub)];
  view.main = { environmentId: hub, sessionThreadId: "bot", botId: "goat", role: "main", state: "active" } as typeof view.main;
  update("1");
  await render();
  await act(async () => { expect(view.session.onSend("only for generation one")).toBe(true); });
  update("3");
  await render();
  expect(view.session.canSend).toBe(true);
  await act(async () => gate.resolve());
  expect(kept.files.get(hub)?.[0]).toMatchObject({
    status: "rejected", expectedPoolOwner: { generation: "1" },
  });
  expect(harness.run.mock.calls.some((call) => call[2].input.intent === "message")).toBe(false);
  observer.close();
});

it("keeps a secondary-only phone on its authorized session for Hub chat and stops on disconnect", async () => {
  const secondary = EnvironmentId.make("only-pair");
  const expectedPoolOwner = { nodeId: "remote-hub", clusterId: "fleet", generation: "4", rosterRevision: "7" };
  const owner = {
    ...expectedPoolOwner, v: 1 as const, phase: "ready" as const, roster: { "origin/goat": "mapped-main" },
  };
  const source = mobilePoolObserver(secondary);
  source.hello(secondary);
  source.apply();
  const frame = { ...healthyStatus, poolOwner: owner, poolMain: { nodeId: owner.nodeId, botId: "mapped-main" } };
  source.status({ ...frame, remoteBots: true });
  const threadId = ThreadId.make("goat2-remote:remote-hub:bot");
  const paired = environment(secondary);
  harness.environments = [paired];
  harness.botRef = bot(secondary);
  harness.poolRoute = mobilePoolRoute([paired], paired);
  expect(harness.poolRoute).toMatchObject({ environmentId: secondary, sourceId: secondary, owner });
  expect(mobilePoolRoute([paired], { ...paired, refused: true })).toBeNull();
  expect(mobilePoolRoute([paired], { ...paired, connected: false })).toBeNull();
  view.main = { environmentId: secondary, sessionThreadId: threadId, botId: "mapped-main", role: "main", state: "active" } as typeof view.main;
  harness.run.mockImplementation(async (_registry, command) => ({
    _tag: "Success",
    value: command === "readPoolBot"
      ? { bot: { ...bot(secondary), threadId }, waitingCount: 0 }
      : { inputId: "accepted", state: "accepted" },
  }));
  await render();
  expect(harness.run.mock.calls[0]?.[2]).toMatchObject({
    environmentId: secondary, input: { botId: "mapped-main", expectedPoolOwner },
  });
  expect(view.session.threadId).toBe(threadId);
  expect(view.session.relayed).toBe(true);
  const calls = harness.run.mock.calls.length;
  expect(await view.session.onChatTab(view.main!, { op: "open" })).toHaveProperty("error");
  expect(harness.run.mock.calls).toHaveLength(calls);
  expect(view.session.historyEnvironmentId).toBe(secondary);
  await act(async () => { expect(view.session.onSend("over the paired connection")).toBe(true); });
  expect(kept.firstSave?.[0]).toMatchObject({ expectedPoolOwner, bot: { environmentId: secondary, threadId } });
  expect(harness.run.mock.calls.at(-1)?.[2]).toMatchObject({
    environmentId: secondary, input: { expectedPoolOwner, replyAddress: { environmentId: secondary, threadId } },
  });
  expect(harness.save).not.toHaveBeenCalled();
  const ready = poolOwnerSnapshot();
  source.status({ ...frame, remoteBots: true });
  expect(poolOwnerSnapshot()).toBe(ready);
  source.status({ ...frame, remoteBots: false });
  expect(poolOwnerSnapshot()).not.toBe(ready);
  expect(mobilePoolRoute([paired], paired, ready)).toEqual(harness.poolRoute);
  expect(mobilePoolRoute([paired], paired)).toBeNull();
  expect(view.session.onSend("unsupported")).toBe(false);
  source.status({ ...frame, remoteBots: true });
  source.close();
  expect(view.session.onSend("after disconnect")).toBe(false);
  expect(mobilePoolRoute([paired], paired)).toBeNull();
});

it("rejects a delayed submit from the previous connection before it can enter the offline queue", async () => {
  const env = EnvironmentId.make("stale-submit");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  await render();
  const lateSend = view.session.onSend;
  expect(view.session.canSend).toBe(true);
  harness.environments = [{ ...environment(env, false), connecting: true }];
  await render();
  expect(lateSend("before the drop")).toBe(false);
  harness.environments = [environment(env)];
  await render();
  expect(view.session.canSend).toBe(true);
  expect(lateSend("after reconnect")).toBe(false);
  expect(kept.saves).toBe(0);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});

it("keeps a refused pooled computer locked while the route is unavailable", async () => {
  const env = EnvironmentId.make("denied-pool");
  harness.environments = [{ ...environment(env, false), connecting: true, refused: true }];
  harness.pickedEnvironmentId = env;
  harness.poolRoute = null;
  await render();
  expect(view.session.refusedBy).toBe(env);
  expect(view.session.historyEnvironmentId).toBeNull();
  expect(view.session.canType).toBe(false);
  expect(view.session.onSend("must not queue")).toBe(false);
  expect(kept.saves).toBe(0);
});
