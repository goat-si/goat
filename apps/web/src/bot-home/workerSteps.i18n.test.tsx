// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { botTaskPullRequestsSpokenLabel, BotTaskPullRequestChips } from "../botHome/BotTaskPullRequestChips.tsx";
import { HostClient } from "../host/client.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { WorkerPanel } from "./WorkerPanel.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-01T12:00:00.000Z";
const step = (body: Parameters<typeof makeItem>[4]) => makeItem("t-w1", "r-1", "i-1", AT, body);

let cleanup: (() => void) | null = null;
beforeAll(async () => {
  await loadWebLocale("ko");
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
});

function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("worker steps in the interface language", () => {
  it("shows the panel's steps and times in Korean, and in English again after a language change", async () => {
    let emit: (frame: HostFrame) => void = () => {};
    const sent: ClientFrame[] = [];
    const transport: Transport = {
      state: "open",
      send: (frame) => void sent.push(frame),
      onFrame: (cb) => ((emit = cb), () => {}),
      onState: () => () => {},
      close: () => {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const cards = sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards")!;
    const card = {
      id: "t-w1", kind: "worker", title: "Compile release", projectId: null, botId: "main", parent: { threadId: "t-main", byItemId: "sub-1" },
      engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/repo" },
      engineRef: null, status: "running", activeRunStartedAt: AT, needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
      followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "e1", appliedSeq: 1, cardSeq: 1,
    } as unknown as ThreadCard;
    emit({ type: "card_changed", subId: cards.subId, card });
    emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    setWebLocaleForTest("ko");
    const now = () => new Date("2026-12-01T12:01:12.000Z");
    const host = mount(
      <HostProvider value={{ client, desktop: false, build: null, now }}>
        <WorkerPanel threadId="t-w1" onBack={() => {}} onOpen={() => {}} />
      </HostProvider>,
    );
    const thread = sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread")!;
    act(() => {
      emit({ type: "thread_event", subId: thread.subId, threadId: "t-w1", line: makeLine(1, AT, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }) });
      emit({ type: "thread_caught_up", subId: thread.subId, threadId: "t-w1", cursor: { epoch: "e1", seq: 1 } });
      emit({ type: "item_started", subId: thread.subId, threadId: "t-w1", item: step({ type: "command_execution", input: "cat src/app.tsx", output: "" }) });
    });
    await act(() => expect.poll(() => host.querySelector("[data-worker-step]")?.textContent).toContain("src/app.tsx 읽는 중"));
    expect(host.querySelector("[data-worker-meta]")?.textContent).toContain("1분 12초");
    act(() => setWebLocaleForTest("en"));
    expect(host.querySelector("[data-worker-meta]")?.textContent).toContain("1m 12s");
    expect(host.querySelector("[data-worker-step]")?.textContent).toContain("Reading src/app.tsx");
  });

  it("speaks a task's pull requests in Korean", () => {
    const pullRequests = [
      { repository: "goat-si/goat", number: 41, state: "open" },
      { repository: "goat-si/goat", number: 42, state: "merged" },
      { repository: "goat-si/goat", number: 43, state: "closed" },
    ];
    expect(botTaskPullRequestsSpokenLabel(pullRequests, "ko")).toBe(
      "풀 리퀘스트 goat-si/goat#41, 열림, 풀 리퀘스트 goat-si/goat#42, 병합됨, " + webT("botHome.tasks.morePullRequestOne", undefined, "ko"),
    );
    expect(botTaskPullRequestsSpokenLabel(pullRequests, "en")).toBe(
      "Pull request goat-si/goat#41, open, Pull request goat-si/goat#42, merged, 1 more pull request",
    );
    setWebLocaleForTest("ko");
    const host = mount(<BotTaskPullRequestChips pullRequests={pullRequests.slice(0, 1)} compactSingleLine />);
    expect(host.textContent).toContain("풀 리퀘스트 goat-si/goat#41, 열림");
    expect(host.textContent).not.toMatch(/Open|Pull request/);
  });
});
