// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { threadKey } from "../../../host/threadIdentity.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { Transport } from "../../../host/transport.ts";
import { useQuietThreadShell, useThreadShell } from "./entities.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("resolves remote ancestry through colliding local cards in both shell selectors", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const card = (id: string, parent: string | null, remote: boolean): ThreadCard => ({
    id, title: id, kind: "user", botId: null, projectId: null,
    parent: parent ? { threadId: parent } : null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "",
    children: { running: 0, total: 0 }, followUpMode: "followup", archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
    ...(remote ? { machine } : {}),
  } as ThreadCard);
  const cards = [card("child", "parent", true), card("parent", "remote-root", true), card("remote-root", null, true), card("parent", "local-root", false), card("local-root", null, false)];
  const transport: Transport = { state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {} };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: Object.fromEntries(cards.map(c => [threadKey(c.id, c.machine), c])), bots: {} }), save() {} }, demo: null });
  const ref = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make("child"));
  let regular: ReturnType<typeof useThreadShell> = null;
  let quiet: ReturnType<typeof useQuietThreadShell> = null;
  function Probe() { regular = useThreadShell(ref); quiet = useQuietThreadShell(ref); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } }, createElement(Probe))));
    expect(regular?.lineage?.rootThreadId).toBe("remote-root");
    expect(quiet?.lineage?.rootThreadId).toBe("remote-root");
  } finally { act(() => root.unmount()); client.close(); }
});

it("resolves remote launcher through colliding local cards in both shell selectors", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const card = (id: string, parent: string | null, remote: boolean): ThreadCard => ({
    id, title: id, kind: "user", botId: null, projectId: null,
    parent: parent ? { threadId: parent } : null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "",
    children: { running: 0, total: 0 }, followUpMode: "followup", archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
    ...(remote ? { machine } : {}),
  } as ThreadCard);
  const child = { ...card("child", null, true), launchedBy: { kind: "launch", threadId: "launcher", environmentId: "peer", environmentLabel: null, threadTitle: null, via: "thread_launch" } } as ThreadCard;
  const cards = [child, { ...card("launcher", null, true), title: "Remote launcher" }, { ...card("launcher", null, false), title: "Local launcher" }];
  const transport: Transport = { state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {} };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: Object.fromEntries(cards.map(c => [threadKey(c.id, c.machine), c])), bots: {} }), save() {} }, demo: null });
  const ref = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make("child"));
  let regular: ReturnType<typeof useThreadShell> = null;
  let quiet: ReturnType<typeof useQuietThreadShell> = null;
  function Probe() { regular = useThreadShell(ref); quiet = useQuietThreadShell(ref); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } }, createElement(Probe))));
    expect(regular?.source.launchedBy?.threadTitle).toBe("Remote launcher");
    expect(quiet?.source.launchedBy?.threadTitle).toBe("Remote launcher");
  } finally { act(() => root.unmount()); client.close(); }
});

it("re-renders useQuietThreadShell live when card.pullRequests or card.backgroundWake changes", () => {
  vi.useFakeTimers();
  let frameCb: ((frame: import("@goat2/contracts-rs").HostFrame) => void) | null = null;
  let stateCb: ((state: "open" | "closed") => void) | null = null;
  let cardsSubId: string | null = null;
  const baseCard = {
    id: "t-pr", title: "PR thread", kind: "user", botId: null, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "",
    children: { running: 0, total: 0 }, followUpMode: "followup", archivedAt: null,
    updatedAt: "2026-12-04T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
  } as ThreadCard;
  const transport: Transport = {
    state: "open",
    send(frame) {
      if (frame.type === "subscribe_cards") cardsSubId = frame.subId;
    },
    close() {},
    onState: (cb) => { stateCb = cb as never; return () => { stateCb = null; }; },
    onFrame: (cb) => { frameCb = cb; return () => { frameCb = null; }; },
  };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards: { "t-pr": baseCard }, bots: {} }), save() {} },
    demo: null,
  });
  stateCb?.("open");
  expect(cardsSubId).not.toBeNull();
  const ref = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-pr"));
  let quiet: ReturnType<typeof useQuietThreadShell> = null;
  function Probe() { quiet = useQuietThreadShell(ref); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } }, createElement(Probe))));
    expect(quiet?.pullRequests).toEqual([]);
    expect(quiet?.source.latestRunBackgroundWake).toBeUndefined();

    const updatedCard: ThreadCard = {
      ...baseCard,
      cardSeq: 2,
      backgroundWake: true,
      pullRequests: [
        {
          host: "github.com",
          repository: "goat-si/goat",
          number: 91,
          url: "https://github.com/goat-si/goat/pull/91",
          state: "open",
          title: "Live PR update",
          headBranch: "feat/live",
          baseBranch: "goat2",
          isDraft: false,
          watching: true,
          watchHolding: true,
          watchStartedAt: "2026-12-04T12:01:00.000Z",
        },
      ],
    };
    act(() => {
      frameCb?.({ type: "card_changed", subId: cardsSubId!, card: updatedCard } as never);
      vi.runOnlyPendingTimers();
    });
    expect(quiet?.pullRequests).toHaveLength(1);
    expect(quiet?.pullRequests[0]?.number).toBe(91);
    expect(quiet?.pullRequests[0]?.watch?.checksPending).toBe(true);
    expect(quiet?.source.latestRunBackgroundWake).toBe(true);
  } finally {
    act(() => root.unmount());
    client.close();
    vi.useRealTimers();
  }
});
