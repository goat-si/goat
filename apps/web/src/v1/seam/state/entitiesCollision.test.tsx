// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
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
