// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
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
  let regular: ReturnType<typeof useThreadShell> = null as ReturnType<typeof useThreadShell>;
  let quiet: ReturnType<typeof useQuietThreadShell> = null as ReturnType<typeof useQuietThreadShell>;
  function Probe() { regular = useThreadShell(ref); quiet = useQuietThreadShell(ref); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0], createElement(Probe))));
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
  let regular: ReturnType<typeof useThreadShell> = null as ReturnType<typeof useThreadShell>;
  let quiet: ReturnType<typeof useQuietThreadShell> = null as ReturnType<typeof useQuietThreadShell>;
  function Probe() { regular = useThreadShell(ref); quiet = useQuietThreadShell(ref); return null; }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0], createElement(Probe))));
    expect(regular?.source.launchedBy?.threadTitle).toBe("Remote launcher");
    expect(quiet?.source.launchedBy?.threadTitle).toBe("Remote launcher");
  } finally { act(() => root.unmount()); client.close(); }
});

// P2 "Launchers fall back to a colliding local card": a remote launcher whose card is missing never takes the title of
// the local thread with its id; one on this machine's own mesh node (the fleet's local node) still resolves locally.
it("never names a missing remote launcher after the same-id local thread", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const card = (id: string, remote: boolean, extra: Partial<ThreadCard> = {}): ThreadCard => ({
    id, title: id, kind: "user", botId: null, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "",
    children: { running: 0, total: 0 }, followUpMode: "followup", archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
    ...(remote ? { machine } : {}), ...extra,
  } as ThreadCard);
  const launched = (environmentId: string | null) =>
    ({ kind: "launch", threadId: "launcher", environmentId, environmentLabel: null, threadTitle: null, via: "thread_launch" }) as NonNullable<ThreadCard["launchedBy"]>;
  const titleFor = (child: ThreadCard, localNodeId: string | null) => {
    const cards = [child, card("launcher", false, { title: "Local launcher" })];
    const transport: Transport = { state: "open", send() {}, close() {}, onState: () => () => {}, onFrame: () => () => {} };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: Object.fromEntries(cards.map(c => [threadKey(c.id, c.machine), c])), bots: {} }), save() {} }, demo: null });
    if (localNodeId !== null) {
      const snapshot = { localNodeId, machines: [{ status: { machine: { nodeId: localNodeId, name: "This Mac" }, state: "online" } }] };
      const feed = { snapshot, unavailable: null };
      (client as unknown as { publishFleet(feed: unknown): void }).publishFleet(feed);
      (client as unknown as { watchFleetSummary: (cb: (f: unknown) => void) => () => void }).watchFleetSummary = (cb) => {
        cb(feed);
        return () => {};
      };
    }
    const ref = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make("child"));
    let regular: ReturnType<typeof useThreadShell> = null as ReturnType<typeof useThreadShell>;
    let quiet: ReturnType<typeof useQuietThreadShell> = null as ReturnType<typeof useQuietThreadShell>;
    function Probe() { regular = useThreadShell(ref); quiet = useQuietThreadShell(ref); return null; }
    const root = createRoot(document.createElement("div"));
    try {
      act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0], createElement(Probe))));
      return [regular?.source.launchedBy?.threadTitle ?? null, quiet?.source.launchedBy?.threadTitle ?? null];
    } finally { act(() => root.unmount()); client.close(); }
  };
  // Launched on the child's own machine (no environment id), or on a machine this map holds no card of.
  for (const environmentId of [null, "studio"]) {
    const [regular, quiet] = titleFor(card("child", true, { launchedBy: launched(environmentId) }), "this-mac");
    expect(regular).not.toBe("Local launcher");
    expect(quiet).not.toBe("Local launcher");
  }
  expect(titleFor(card("child", true, { launchedBy: launched("this-mac") }), "this-mac")).toEqual(["Local launcher", "Local launcher"]);
});
