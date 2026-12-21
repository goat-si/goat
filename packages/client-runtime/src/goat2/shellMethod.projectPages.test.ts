import { describe, expect, it } from "@effect/vitest";
import { ORCHESTRATION_V2_WS_METHODS, ProjectId, type OrchestrationV2ShellStreamItem } from "@goat2/contracts";
import type { ClientFrame, ThreadCard } from "@goat2/contracts-rs";
import { Deferred, Effect, Fiber, Queue, Stream } from "effect";
import { projectCardPagerFor } from "@goat2/client-runtime/goat2/projectPages";
import {
  GOAT2_CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY,
  GOAT2_FLEET_THREAD_PAGES_CAPABILITY,
  GOAT2_LAUNCH_PAGES_CAPABILITY,
} from "@goat2/client";
import { ensureGoat2BotsSnapshot } from "./botMethods.ts";
import { getGoat2RecordedCard } from "./threadRegistry.ts";
import { createGoat2ShellCursorStore, registerGoat2Methods, subscribeGoat2Shell, type SubscribeGoat2ShellOptions } from "./shellMethod.ts";
import { searchGoat2Threads } from "./searchMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const card = (id: string): ThreadCard => ({
  id, kind: "human", title: id, projectId: "p", botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "ep", appliedSeq: 1, cardSeq: 1,
} as ThreadCard);
const page = { projectId: "p", totalCount: 11, remaining: 1, before: "ten" };
const caught = { type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 11 } };
const remote = { nodeId: "peer", name: "Peer" };
const peers = {
  subscribe_projects: [{ type: "projects" as const, projects: [] }],
  subscribe_inbox: [{ type: "inbox" as const, items: [] }],
};
type Host = ReturnType<typeof makeHostDouble>;

const open = (host: Host, options: SubscribeGoat2ShellOptions = {}) => Effect.gen(function* () {
  const wire = yield* makeGoat2Wire(host.socket);
  const queue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
  const fiber = yield* subscribeGoat2Shell(wire, {}, { cursorStore: createGoat2ShellCursorStore(), includeRemote: true, ...options })
    .pipe(Stream.runForEach(item => Queue.offer(queue, item)), Effect.forkScoped);
  const first = yield* Queue.take(queue);
  if (first.kind !== "snapshot") throw new Error("missing snapshot");
  expect(yield* Queue.take(queue)).toEqual({ kind: "synchronized" });
  return { wire, queue, fiber, snapshot: first.snapshot };
});

const pagedHost = (capabilities: readonly string[] = []) => Effect.gen(function* () {
  const requests = yield* Queue.unbounded<Extract<ClientFrame, { type: "subscribe_cards" }>>();
  const host = makeHostDouble({
    ...(capabilities.length > 0
      ? {
          hello: {
            type: "phone_hello",
            hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [...capabilities], hostVersion: "test" },
            environmentId: "machine",
            label: "Machine",
            phoneId: "abcdefghijklmnopqrstuvwxyz",
          },
        }
      : {}),
    subscriptions: peers,
    onSend(frame, { push }) {
      if (frame.type !== "subscribe_cards") return;
      Queue.offerUnsafe(requests, frame);
      if (!frame.projectPage) {
        push({ ...caught, subId: frame.subId });
        return;
      }
      if (frame.projectPage.kind !== "initial") return;
      const { subId } = frame;
      push({ type: "card_changed", subId, card: card("first") });
      push({ type: "card_page", subId, pages: [page, { ...page, nodeId: remote.nodeId }] });
      push({ ...caught, subId });
    },
  });
  return { host, requests, pager: projectCardPagerFor("machine") };
});

describe("GOAT 2 mobile project pages", () => {
  it.effect("requests a settled window on cold boot and never persists it as a full baseline", () =>
    Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: peers,
        onSend(frame, { push }) {
          if (frame.type !== "subscribe_cards") return;
          const paged = "projectPage" in frame;
          for (let i = 0; i < (paged ? 10 : 11); i++) {
            push({ type: "card_changed", subId: frame.subId, card: card(String(i)) });
          }
          if (paged) push({ type: "card_page", subId: frame.subId, pages: [page] });
          push({ ...caught, subId: frame.subId });
        },
      });
      const writes: unknown[] = [];
      const cursorStore = createGoat2ShellCursorStore();
      const { snapshot } = yield* open(host, {
        cursorStore,
        saveCursor: (_, value) => { writes.push(value); },
        saveBaseline: (_, value) => { writes.push(value); },
      });
      expect(snapshot.threads).toHaveLength(10);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toEqual([
        expect.objectContaining({ after: null, includeRemote: true, projectPage: { kind: "initial", sort: "settled" } }),
      ]);
      expect(cursorStore.get("machine")?.cursor).toBeNull();
      expect(writes).toEqual([null, null]);
    }));

  it.effect("asks a host that pages launched threads for launch pages, and only that host", () =>
    Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: peers,
        hello: { type: "phone_hello", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [GOAT2_LAUNCH_PAGES_CAPABILITY], hostVersion: "test" },
          environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz" },
        onSend(frame, { push }) {
          if (frame.type !== "subscribe_cards") return;
          push({ type: "card_changed", subId: frame.subId, card: card("first") });
          push({ type: "card_page", subId: frame.subId, pages: [{ projectId: null, parentThreadId: "first", totalCount: 1344, remaining: 1334, before: "ten" }] });
          push({ ...caught, subId: frame.subId });
        },
      });
      yield* open(host);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toEqual([
        expect.objectContaining({ after: null, projectPage: { kind: "initial", sort: "settled", launchChildren: true } }),
      ]);
      expect(host.sent.find(frame => frame.type === "subscribe_cards")?.projectPage).not.toHaveProperty("crossMachineLaunchChildren");
      expect(projectCardPagerFor("machine").launchPage("first")).toMatchObject({ totalCount: 1344, remaining: 1334 });
      expect(projectCardPagerFor("machine").crossMachineLaunchSupported).toBe(false);
    }));

  it.effect("opts into crossMachineLaunchChildren when phone_hello advertises launch_pages/2", () =>
    Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: peers,
        hello: {
          type: "phone_hello",
          hello: {
            protocolVersion: 1,
            minProtocolVersion: 1,
            capabilities: [GOAT2_LAUNCH_PAGES_CAPABILITY, GOAT2_CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY],
            hostVersion: "test",
          },
          environmentId: "machine",
          label: "Machine",
          phoneId: "abcdefghijklmnopqrstuvwxyz",
        },
        onSend(frame, { push }) {
          if (frame.type !== "subscribe_cards") return;
          push({ type: "card_changed", subId: frame.subId, card: card("GOAT2GOAT") });
          push({
            type: "card_page",
            subId: frame.subId,
            pages: [{ projectId: null, parentThreadId: "GOAT2GOAT", totalCount: 1000, remaining: 990, before: "launch-x-ten" }],
          });
          push({ ...caught, subId: frame.subId });
        },
      });
      const { fiber } = yield* open(host);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toEqual([
        expect.objectContaining({
          after: null,
          projectPage: { kind: "initial", sort: "settled", launchChildren: true, crossMachineLaunchChildren: true },
        }),
      ]);
      const pager = projectCardPagerFor("machine");
      expect(pager.launchPage("GOAT2GOAT")).toMatchObject({ totalCount: 1000, remaining: 990 });
      expect(pager.crossMachineLaunchSupported).toBe(true);
      yield* Fiber.interrupt(fiber);
      expect(pager.crossMachineLaunchSupported).toBe(false);
    }));

  it.effect("hydrates a remote body hit before folder filtering despite a same-id local card", () =>
    Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: peers,
        command: () => ({ type: "command_result", ok: true, value: {
          searchThreads: {
            matches: [{ threadId: "a", host: remote.nodeId, title: "A", status: "idle", archived: false,
              source: "assistant", snippet: "needle", updatedAt: "2026-11-01T00:00:00Z" }],
            total: 1, hasMore: false, nextOffset: null, truncated: false, indexComplete: true,
          },
        } }),
        onSend(frame, { push }) {
          if (frame.type !== "subscribe_cards") return;
          const { subId } = frame;
          if (frame.projectPage?.kind === "lookup") {
            push({ type: "card_changed", subId, card: { ...card("a"), projectId: null, machine: remote } });
            push({ type: "card_page", subId, pages: [] });
            return;
          }
          push({ type: "card_changed", subId, card: card("a") });
          if ("projectPage" in frame) push({ type: "card_page", subId, pages: [page] });
          push({ ...caught, subId });
        },
      });
      const { wire } = yield* open(host);
      const folder = ProjectId.make("goat2-folder:remote:peer:/repo");
      const result = yield* searchGoat2Threads(wire, { query: "needle", projectIds: [folder] });
      expect(result.matches).toMatchObject([{ threadId: "goat2-remote:peer:a", projectId: folder, snippet: "needle" }]);
      expect(host.sent).toContainEqual(expect.objectContaining({
        type: "subscribe_cards", includeRemote: true, projectPage: { kind: "lookup", nodeId: "peer", threadIds: ["a"] },
      }));
    }));

  it.effect("folds a terminal page once, keeping live changes, removals and sibling cards", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost();
      const cursorStore = createGoat2ShellCursorStore();
      const { wire, queue } = yield* open(host, { cursorStore });
      const live = yield* Queue.take(requests);
      expect(pager).toBe(projectCardPagerFor("machine"));
      expect(pager).not.toBe(projectCardPagerFor("other"));
      const result = pager.next(page);
      expect(pager.next(page)).toBe(result);
      const read = yield* Queue.take(requests);
      expect(read.subId).not.toBe(live.subId);
      expect(read).toMatchObject({
        after: null, includeRemote: true,
        projectPage: { kind: "next", sort: "settled", projectId: "p", before: "ten" },
      });
      host.push({ type: "cards_changed", subId: read.subId, cards: [card("deleted"), card("changed"), card("old")] });
      host.push({ type: "card_removed", subId: live.subId, threadId: "deleted" });
      host.push({ type: "card_changed", subId: live.subId, card: { ...card("changed"), title: "live" } });
      host.push({ type: "card_page", subId: read.subId, pages: [{ ...page, remaining: 0, before: null }] });
      expect(yield* Effect.promise(() => result)).toBe(true);
      expect(host.sent).toContainEqual({ type: "unsubscribe", subId: read.subId });
      expect(host.sent).not.toContainEqual({ type: "unsubscribe", subId: live.subId });
      expect(getGoat2RecordedCard(wire, "deleted")).toBeUndefined();
      expect(getGoat2RecordedCard(wire, "changed")?.title).toBe("live");
      expect(getGoat2RecordedCard(wire, "first")).toBeDefined();
      expect(getGoat2RecordedCard(wire, "old")).toBeDefined();
      expect(yield* Queue.take(queue)).toMatchObject({ kind: "thread.updated", thread: { title: "live" } });
      expect(yield* Queue.take(queue)).toMatchObject({ kind: "thread.updated", thread: { id: "old" } });
      expect(cursorStore.get("machine")?.cursor).toBeNull();
      expect(pager.getSnapshot()).toMatchObject([{ remaining: 0 }, { nodeId: "peer", remaining: 1 }]);
    }));

  it.effect("invalidates pending reads on remote reset and on shell finalization", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost();
      const { wire, fiber } = yield* open(host);
      const live = yield* Queue.take(requests);
      const result = pager.next({ ...page, nodeId: "peer" });
      const read = yield* Queue.take(requests);
      host.push({ type: "card_changed", subId: read.subId, card: { ...card("stale"), machine: remote } });
      host.push({ type: "cards_reset", subId: live.subId, machine: remote, reason: "epoch_changed", epoch: "new" });
      expect(yield* Effect.promise(() => result)).toBe(false);
      expect(host.sent).toContainEqual({ type: "unsubscribe", subId: read.subId });
      expect(getGoat2RecordedCard(wire, "stale", "peer")).toBeUndefined();
      expect(pager.getSnapshot()).toMatchObject([{ projectId: "p", before: "ten" }]);
      const search = pager.search("old");
      const pending = yield* Queue.take(requests);
      yield* Fiber.interrupt(fiber);
      expect(yield* Effect.promise(() => search)).toBe(false);
      expect(host.sent).toContainEqual({ type: "unsubscribe", subId: pending.subId });
      expect(yield* Effect.promise(() => pager.lookup(["old"]))).toBe(false);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toHaveLength(3);
    }));

  it.effect("reboots partial coverage cursorless and never probes a downgraded host", () =>
    Effect.gen(function* () {
      const { host, pager } = yield* pagedHost();
      const cursorStore = createGoat2ShellCursorStore();
      const initial = yield* open(host, { cursorStore });
      yield* Fiber.interrupt(initial.fiber);
      const legacy = makeHostDouble({ subscriptions: {
        ...peers,
        subscribe_cards: [{ type: "card_changed", card: card("legacy") }, { type: "cards_caught_up", cursor: caught.cursor }],
      } });
      const resumed = yield* open(legacy, {
        cursorStore, loadBaseline: () => ({ cards: [card("stale")], cursor: caught.cursor }),
      });
      expect(resumed.snapshot.threads.map(t => t.id)).toEqual(["legacy"]);
      expect(pager.getSnapshot()).toEqual([]);
      expect(yield* Effect.promise(() => pager.lookup(["missing"]))).toBe(false);
      expect(legacy.sent.filter(frame => frame.type === "subscribe_cards")).toEqual([
        expect.objectContaining({ after: null, projectPage: { kind: "initial", sort: "settled" } }),
      ]);
      yield* Fiber.interrupt(resumed.fiber);
      const delta = makeHostDouble({ subscriptions: {
        ...peers, subscribe_cards: [{ type: "cards_caught_up", cursor: caught.cursor }],
      } });
      const full = yield* open(delta, { cursorStore });
      expect(full.snapshot.threads.map(t => t.id)).toEqual(["legacy"]);
      const sub = delta.sent.find(frame => frame.type === "subscribe_cards");
      expect(sub?.after).toEqual(caught.cursor);
      expect(sub).not.toHaveProperty("projectPage");
    }));

  it.effect("waits for both acknowledgements before looking up a restored remote selection", () =>
    Effect.gen(function* () {
      const requests = yield* Queue.unbounded<string>();
      const host = makeHostDouble({
        subscriptions: peers,
        onSend(frame, { push }) {
          if (frame.type === "subscribe_thread") Queue.offerUnsafe(requests, frame.subId);
          if (frame.type !== "subscribe_cards") return;
          const { subId } = frame;
          Queue.offerUnsafe(requests, subId);
          if (frame.projectPage?.kind === "lookup") {
            push({ type: "card_changed", subId, card: { ...card("selected"), machine: remote } });
            push({ type: "card_page", subId, pages: [] });
          }
        },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* registerGoat2Methods()[ORCHESTRATION_V2_WS_METHODS.subscribeThread](wire, {
        threadId: "goat2-remote:peer:selected",
      }).pipe(Stream.runDrain, Effect.forkScoped);
      yield* Queue.take(requests);
      const items = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
      yield* subscribeGoat2Shell(wire, {}, { cursorStore: createGoat2ShellCursorStore(), includeRemote: true })
        .pipe(Stream.runForEach(item => Queue.offer(items, item)), Effect.forkScoped);
      const subId = yield* Queue.take(requests);
      host.push({ type: "card_page", subId, pages: [{ ...page, nodeId: "peer" }] });
      const pager = projectCardPagerFor("machine");
      expect(yield* Effect.promise(() => pager.lookup(["selected"], "peer"))).toBe(false);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toHaveLength(1);
      host.push({ ...caught, subId });
      const read = yield* Queue.take(requests);
      expect(host.sent).toContainEqual(expect.objectContaining({
        type: "subscribe_cards", subId: read, projectPage: { kind: "lookup", threadIds: ["selected"], nodeId: "peer" },
      }));
      expect((yield* Queue.take(items)).kind).toBe("snapshot");
      expect((yield* Queue.take(items)).kind).toBe("synchronized");
      expect(yield* Queue.take(items)).toMatchObject({ kind: "thread.updated", thread: { id: "goat2-remote:peer:selected" } });
      expect(pager.getSnapshot()).toMatchObject([{ nodeId: "peer", before: "ten", remaining: 1 }]);
    }));

  it.effect("uses one bounded boot even when the bot list opens during baseline loading", () =>
    Effect.gen(function* () {
      const { host } = yield* pagedHost();
      const wire = yield* makeGoat2Wire(host.socket);
      const loading = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      const items = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
      yield* subscribeGoat2Shell(wire, {}, {
        cursorStore: createGoat2ShellCursorStore(),
        loadBaseline: () => {
          Deferred.doneUnsafe(loading, Effect.void);
          return Effect.runPromise(Deferred.await(release).pipe(Effect.as(null)));
        },
      }).pipe(Stream.runForEach(item => Queue.offer(items, item)), Effect.forkScoped);
      yield* Deferred.await(loading);
      const bots = yield* ensureGoat2BotsSnapshot(wire).pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.succeed(release, undefined);
      expect((yield* Queue.take(items)).kind).toBe("snapshot");
      yield* Fiber.join(bots);
      expect(host.sent.filter(frame => frame.type === "subscribe_cards")).toEqual([
        expect.objectContaining({ projectPage: { kind: "initial", sort: "settled" } }),
      ]);
    }));

  it.effect("rejects an unterminated page on legacy caught_up and retries without advancing", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost();
      const { wire } = yield* open(host);
      yield* Queue.take(requests);
      const first = pager.next(page);
      const read = yield* Queue.take(requests);
      host.push({ type: "card_changed", subId: read.subId, card: card("ignored") });
      host.push({ ...caught, subId: read.subId });
      expect(yield* Effect.promise(() => first)).toBe(false);
      expect(host.sent).toContainEqual({ type: "unsubscribe", subId: read.subId });
      expect(getGoat2RecordedCard(wire, "ignored")).toBeUndefined();
      expect(pager.getSnapshot()[0]).toMatchObject({ before: "ten", failed: true, loading: false });
      const second = pager.next(page);
      const retry = yield* Queue.take(requests);
      expect(retry.projectPage).toEqual(read.projectPage);
      host.push({ type: "card_page", subId: retry.subId, pages: [{ ...page, remaining: 0, before: null }] });
      expect(yield* Effect.promise(() => second)).toBe(true);
      expect(pager.getSnapshot()[0]).toMatchObject({ remaining: 0, failed: false, loading: false });
    }));

  it.effect("invalidates a complete cursor when a partial remote replacement is interrupted", () =>
    Effect.gen(function* () {
      const host = makeHostDouble({ subscriptions: {
        ...peers, subscribe_cards: [{ type: "card_page", pages: [] }, { type: "cards_caught_up", cursor: caught.cursor }],
      } });
      const cursorStore = createGoat2ShellCursorStore();
      const invalidated = yield* Deferred.make<void>();
      const { fiber } = yield* open(host, {
        cursorStore,
        saveBaseline: (_, value) => {
          if (value === null) Deferred.doneUnsafe(invalidated, Effect.void);
        },
      });
      expect(cursorStore.get("machine")?.cursor).toEqual(caught.cursor);
      const live = host.sent.find(frame => frame.type === "subscribe_cards");
      if (!live) throw new Error("missing live subscription");
      host.push({ type: "card_page", subId: live.subId, nodeId: "peer", pages: [{ ...page, nodeId: "peer" }] });
      yield* Deferred.await(invalidated);
      yield* Fiber.interrupt(fiber);
      expect(cursorStore.get("machine")?.cursor).toBeNull();
    }));

  it.effect("stops accepting search cards at the first terminal frame in a batch", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost();
      const { wire } = yield* open(host);
      yield* Queue.take(requests);
      const before = pager.getSnapshot();
      const result = pager.search("match");
      const { subId } = yield* Queue.take(requests);
      host.push({ type: "card_changed", subId, card: card("match") });
      host.push({ type: "card_page", subId, pages: [] });
      host.push({ type: "card_changed", subId, card: card("late") });
      expect(yield* Effect.promise(() => result)).toBe(true);
      expect(getGoat2RecordedCard(wire, "match")).toBeDefined();
      expect(getGoat2RecordedCard(wire, "late")).toBeUndefined();
      expect(pager.getSnapshot()).toBe(before);
    }));

  it.effect("declines fleet list reads without sending frames when host does not advertise fleet_thread_pages/1", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost();
      yield* open(host);
      yield* Queue.take(requests);
      expect(pager.fleetListSupported).toBe(false);
      expect(yield* Effect.promise(() => pager.list({ nodeId: "node-100", limit: 50 }))).toBe(false);
      expect(yield* Queue.size(requests)).toBe(0);
    }));

  it.effect("pages threads on machine #100 via fleet list reads when host advertises fleet_thread_pages/1", () =>
    Effect.gen(function* () {
      const { host, requests, pager } = yield* pagedHost([GOAT2_FLEET_THREAD_PAGES_CAPABILITY]);
      const { wire, queue } = yield* open(host);
      yield* Queue.take(requests);
      expect(pager.fleetListSupported).toBe(true);
      const node100 = { nodeId: "node-100", name: "Machine 100" };
      const pending = pager.list({ nodeId: "node-100", limit: 50 });
      const read = yield* Queue.take(requests);
      expect(read).toMatchObject({
        after: null,
        includeRemote: true,
        projectPage: { kind: "list", nodeId: "node-100", limit: 50 },
      });
      host.push({ type: "card_changed", subId: read.subId, card: { ...card("m100-t0000"), machine: node100 } });
      host.push({
        type: "card_page",
        subId: read.subId,
        pages: [{ projectId: null, nodeId: "node-100", before: null, totalCount: 200, remaining: 0 }],
      });
      expect(yield* Effect.promise(() => pending)).toBe(true);
      expect(getGoat2RecordedCard(wire, "m100-t0000", "node-100")).toBeDefined();
      expect(yield* Queue.take(queue)).toMatchObject({
        kind: "thread.updated",
        thread: { id: "goat2-remote:node-100:m100-t0000" },
      });
    }));
});
