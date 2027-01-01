// @vitest-environment jsdom
import { act } from "react";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTestDom, installJsdomLayoutMocks } from "../test/virtualListLayout.ts";
import { __resetComposerDraftStoreForTests, composerDraftKeyForThread, getComposerDraft, setComposerDraftText } from "../composer/composerDraftStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { AgentsSurface } from "./AgentsSurface.tsx";
import type { LoadAgentDetail } from "./AgentDetail.tsx";
import type { AgentEntry, AgentProjection } from "./model.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const dom = createTestDom();
let activeClient: HostClient | null = null;
const makeClient = () => (activeClient = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: "test" }));
beforeEach(() => { installJsdomLayoutMocks(); });
afterEach(() => { dom.cleanup(); activeClient?.close(); activeClient = null; __resetComposerDraftStoreForTests({ clearStorage: true }); vi.restoreAllMocks(); });

const makeEntry = (patch: Partial<AgentEntry> = {}): AgentEntry => ({
  key: "thread:child-1", origin: "app_owned", parentThreadId: "t-coord", childThreadId: "child-1", viewThreadId: "child-1",
  itemId: null, runId: "run-1", driver: "codex", subagentId: null, title: "Audit Worker", task: "Audit panel",
  providerInstanceId: "codex", model: "gpt-6.1-sol", effort: null, lifecycle: "running", needsYou: false,
  createdAt: Date.parse("2026-12-01T10:00:00Z"), updatedAt: Date.parse("2026-12-01T10:05:00Z"),
  summary: null, canOpen: true, canStop: true, canOpenDetail: true, ...patch,
});
const makeProjection = (entry: AgentEntry): AgentProjection => ({
  entries: [entry],
  counts: { total: 1, running: entry.lifecycle === "running" ? 1 : 0, needsYou: 0, failed: 0, done: entry.lifecycle === "done" ? 1 : 0 },
  loading: false, stale: false, complete: true, nativeAgentsTruncated: false, nativeAgentsDropped: 0, sourceRevision: 1,
});
const wrapSurface = (client: HostClient, entry: AgentEntry, loadDetail: LoadAgentDetail, sendMessage?: (id: string, text: string) => Promise<void>) => (
  <HostProvider value={{ client, now: () => new Date("2026-12-01T10:05:00Z"), desktop: false, build: null }}>
    <ProvidersProvider port={null}>
      <AgentsSurface projection={makeProjection(entry)} providers={[]} visible selectedAgentKey={entry.key} loadDetail={loadDetail} onOpenThread={() => {}} {...(sendMessage ? { sendMessage } : {})} />
    </ProvidersProvider>
  </HostProvider>
);

describe("agentDetailDraftState + AgentsSurface persistence", () => {
  it("keeps app_owned AgentDetail mounted across runId->null completion and persists drafts in composerDraftStore", async () => {
    const client = makeClient();
    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({ kind: "available", activity: null, finalResponse: "First turn done." }));
    const sendMessage = vi.fn(async () => {});
    const { host, root } = dom.mount();
    const renderSurface = (entry: AgentEntry) => act(() => root.render(wrapSurface(client, entry, loadDetail, sendMessage)));

    renderSurface(makeEntry());
    await vi.waitFor(() => { expect(loadDetail).toHaveBeenCalledTimes(1); });
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;
    act(() => { setComposerDraftText(composerDraftKeyForThread("child-1"), "follow-up note"); });
    expect(textbox.textContent).toContain("follow-up note");

    renderSurface(makeEntry({ runId: null, lifecycle: "done" }));
    expect(host.querySelector('[role="textbox"]')).toBe(textbox);
    expect(loadDetail).toHaveBeenCalledTimes(1);
    expect(host.querySelector("[data-agent-detail-skeleton]")).toBeNull();
    expect(host.querySelector<HTMLElement>('[role="textbox"]')?.textContent).toContain("follow-up note");

    await act(async () => { host.querySelector<HTMLButtonElement>('button[aria-label="Send"]')?.click(); await Promise.resolve(); });
    expect(sendMessage).toHaveBeenCalledWith("child-1", "follow-up note");
    expect(getComposerDraft(composerDraftKeyForThread("child-1")).text).toBe("");
  });

  it("clears stale detail synchronously on replacement non-null runId and aborts the previous load", async () => {
    const client = makeClient();
    const signals: AbortSignal[] = [];
    const loadDetail = vi.fn<LoadAgentDetail>(async (entry, signal) => {
      signals.push(signal);
      if (entry.runId === "run-1") return { kind: "available", activity: "Old activity", finalResponse: "Old response" };
      return new Promise(() => {});
    });
    const { host, root } = dom.mount();
    const renderSync = (entry: AgentEntry) => flushSync(() => root.render(wrapSurface(client, entry, loadDetail)));

    renderSync(makeEntry({ runId: "run-1" }));
    await vi.waitFor(() => { expect(host.querySelector("[data-agent-detail-skeleton]")).toBeNull(); });
    renderSync(makeEntry({ runId: "replacement-run" }));
    expect(host.querySelector("[data-agent-detail-skeleton]")).not.toBeNull();
    await vi.waitFor(() => { expect(signals).toHaveLength(2); });
    expect(signals[0]?.aborted).toBe(true);
    expect(loadDetail.mock.calls[1]?.[0].runId).toBe("replacement-run");
  });
});
