// @vitest-environment jsdom
// Bot worker steps in the person's language: every registered GOAT tool has its phrase in all nine catalogs, steps keep
// names, paths and commands as they are, and the panel follows a language change.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { GOAT_MCP_TOOL_NAMES, resolveGoatMcpToolDefinition } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { botTaskPullRequestsSpokenLabel, BotTaskPullRequestChips } from "../botHome/BotTaskPullRequestChips.tsx";
import { goatToolStepKey } from "../botHome/workerStepTools.ts";
import { HostClient } from "../host/client.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { loadWebLocale, setWebLocaleForTest, SUPPORTED_WEB_LOCALES, webT } from "../i18n/index.ts";
import { uploadBotAvatarImage } from "./botAvatarApi.ts";
import { formatProactiveDateTime, formatProactiveTimestamp } from "./proactiveClient.ts";
import { WorkerPanel } from "./WorkerPanel.tsx";
import { humanizeToolName, presentTurnItemStep, presentWorkStep } from "./workerStepPresentation.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-01T12:00:00.000Z";
const step = (body: Parameters<typeof makeItem>[4]) => makeItem("t-w1", "r-1", "i-1", AT, body);

let cleanup: (() => void) | null = null;
beforeAll(async () => {
  await Promise.all(SUPPORTED_WEB_LOCALES.map((locale) => loadWebLocale(locale)));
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
  it("has a phrase for both states of every GOAT tool: the tool table's own words in English, translated elsewhere", () => {
    expect(GOAT_MCP_TOOL_NAMES.size).toBeGreaterThan(200);
    for (const name of GOAT_MCP_TOOL_NAMES) {
      const labels = resolveGoatMcpToolDefinition(name)!.labels;
      for (const active of [true, false]) {
        const english = `${active ? labels[1] : labels[2]} ${labels[3]}`;
        const key = goatToolStepKey(labels, active);
        expect(webT(key, undefined, "en"), name).toBe(english);
        for (const locale of SUPPORTED_WEB_LOCALES) {
          if (locale !== "en") expect(webT(key, undefined, locale), `${locale} ${name}`).not.toBe(english);
        }
      }
    }
  });

  it("words each kind of step in Korean and keeps paths, commands and names", () => {
    const label = (body: Parameters<typeof makeItem>[4], active = false) =>
      presentTurnItemStep(step(body), { active, locale: "ko" })?.label;
    const command = (input: string, exitCode = 0) => ({ type: "command_execution" as const, input, exitCode, output: "" });
    expect(label(command("cat src/app.tsx"))).toBe("src/app.tsx 읽음");
    expect(label(command("cat src/app.tsx"), true)).toBe("src/app.tsx 읽는 중");
    expect(label(command("ls"))).toBe("파일 목록 확인함");
    expect(label(command("pnpm test"))).toBe("pnpm test 실행함");
    expect(label(command("pnpm test", 1))).toBe("pnpm test 실패");
    expect(label({ type: "dynamic_tool", toolName: "goat-direct.goat_call", input: { path: "thread.read" } }, true)).toBe("GOAT 스레드 읽는 중");
    expect(label({ type: "dynamic_tool", toolName: "read_file", input: {} })).toBe("파일 읽음");
    expect(label({ type: "dynamic_tool", toolName: "Read", input: {}, toolSummary: "src/app.tsx" })).toBe("src/app.tsx 읽음");
    // A tool this client does not know keeps its own name.
    expect(label({ type: "dynamic_tool", toolName: "mcp__github__list_issues", input: {} })).toBe("List issues");
  });

  it("does not repeat a GOAT tool's English phrase after the translated one", () => {
    const item = step({ type: "dynamic_tool", toolName: "goat-direct.goat_call", input: { path: "thread.read" }, toolSummary: "Read a GOAT thread" });
    expect(presentTurnItemStep(item, { active: false, locale: "ko" })?.label).toBe("GOAT 스레드 읽음");
    expect(presentTurnItemStep(item, { active: false, locale: "en" })?.label).toBe("Read a GOAT thread");
  });

  it("names a step whose item left memory", () => {
    const work = (verb: string, detail: string) =>
      presentWorkStep({ key: "k", verb, detail, status: "completed" }, undefined, { locale: "de" }).label;
    expect(work("Edited", "src/app.tsx")).toBe("src/app.tsx bearbeitet");
    expect(work("Started", "Fix the tests")).toBe("Gestartet · Fix the tests");
    expect(work("Tool", "")).toBe("Werkzeug");
    expect(humanizeToolName("run_command", { active: true, locale: "de" }).label).toBe("Befehl wird ausgeführt");
  });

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

  it("says in Korean that a picture upload has no host to go to", async () => {
    setWebLocaleForTest("ko");
    await expect(uploadBotAvatarImage(new Blob(["x"], { type: "image/png" }))).rejects.toMatchObject({ message: "연결된 호스트가 없어요." });
  });

  it("writes the bot's times in the language and the clock the person chose", () => {
    const at = new Date(2026, 11, 1, 15, 5).getTime();
    using _settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    expect(formatProactiveTimestamp(at, "ko")).toBe("15:05");
    expect(formatProactiveDateTime(at, "ko")).toBe("12월 1일 15:05");
    expect(formatProactiveTimestamp(at, "ko", "12-hour")).toBe("오후 03:05");
  });
});
