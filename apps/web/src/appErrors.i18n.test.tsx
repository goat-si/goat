// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers inbox/inboxSummary.ts, InboxDecisionDetail.tsx, WorktreeCleanupNotice.tsx and worktreeCleanupStore.ts across folders
// Notification, clone-formatting, cleanup preview, artifact error, accessibility announcement, and terminal-close helpers.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ArtifactFrame } from "./artifacts/ArtifactFrame.tsx";
import { InboxScreen, useInboxSummary } from "./inbox/InboxScreen.tsx";
import { setGoat2InboxSource } from "./inbox/source.ts";
import { setGoat2Navigator } from "./npm-shims/tanstack-react-router.tsx";
import { withPreservedScope } from "./settings/SettingsMode.tsx";
import { installCleanupPort, type CleanupFeed } from "./worktreeCleanupStore.ts";
import type { HostClient } from "./host/client.ts";
import { ClipboardWriteError } from "./hooks/useCopyToClipboard";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { announceSidebarVisibility } from "./lib/accessibilityAnnouncements.ts";
import { confirmTerminalClose } from "./lib/terminalCloseConfirm.ts";
import { botAttentionTitle, resultsNotificationBody, resultsNotificationTitle, threadNotificationTitle } from "./notifications/cards.ts";
import { formatCloneFailureMessage, formatCloneProgress } from "./projectCloneFormatting.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const confirm = vi.hoisted(() => vi.fn(async (_message: string) => true));
vi.mock("~/localApi", () => ({ readLocalApi: () => ({ dialogs: { confirm } }) }));
vi.mock("./state/environments", async (original) => {
  const { GOAT2_ENVIRONMENT_ID: id } = await import("./environment");
  const environment = { environmentId: id, connection: { phase: "connected" }, serverConfig: { environment: { capabilities: { worktreeRestore: true } } } };
  return {
    ...(await original<Record<string, unknown>>()),
    useEnvironments: () => ({ environments: [environment] }),
    useEnvironmentIdentities: () => [environment],
    useEnvironment: () => environment,
  };
});
const cleanups: Array<() => void> = [];
async function mount(node: ReactNode): Promise<HTMLElement> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); host.remove(); });
  await act(async () => root.render(node));
  return host;
}

beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("app shell formatting, cleanup preview, artifact error, accessibility and dialog helpers", () => {
  it("marks only the visible Inbox preview explicitly opened for local review", async () => {
    const answers: string[] = [];
    let publish!: (feed: CleanupFeed) => void;
    const feed = (id: string, ready = true): CleanupFeed => ({
      ready,
      report: {
        trigger: "automatic", startedAt: "2026-12-30", finishedAt: "2026-12-30",
        counts: { removed: 0, kept: 0, failed: 0 }, entries: [], bytesFreed: 0, omittedCount: 0,
        worktreePreview: { id, plannedCount: 3, startedAt: "2026-12-30", seenAt: null, activatesAt: null, requiresConfirmation: false },
      },
    });
    let scope = "remote";
    setGoat2Navigator(({ to, search, hash }) => {
      if (to === "/settings/storage" && hash === "storage-cleanup" && typeof search === "object") {
        scope = withPreservedScope({ scopeMachine: scope }, { scopeMachine: String(search.scopeMachine) }).scopeMachine!;
      }
    });
    installCleanupPort({
      watch: (cb) => { publish = cb; cb(feed("first")); return () => {}; },
      respond: async ({ previewId, response }) => { answers.push(previewId + ":" + response); },
    });
    setGoat2InboxSource({ connected: true, waiting: [], cards: {}, threads: {} });
    cleanups.push(() => act(() => { installCleanupPort(null); setGoat2InboxSource(null); setGoat2Navigator(() => {}); }));
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    function Inbox() {
      return <><output>{useInboxSummary().count}</output><InboxScreen onOpenThread={() => {}} /></>;
    }
    const host = await mount(<Inbox />);
    const review = () => host.querySelector<HTMLButtonElement>("main button")!;
    expect(host.querySelector("output")?.textContent).toBe("1");
    expect(host.querySelector("main")?.textContent).toContain("GOAT이 워크트리 3개를 정리할 예정이에요");
    const first = review();
    expect(first.textContent).toBe("열기");
    await act(async () => first.click());
    focus.mockReturnValue(true);
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    await act(async () => first.click());
    visibility.mockRestore();
    await act(async () => publish(feed("second")));
    await act(async () => first.click());
    expect(answers).toEqual([]);
    expect(scope).toBe("remote");
    const previous = review();
    const previousFeed = publish;
    await act(async () => installCleanupPort({
      watch: (cb) => { publish = cb; cb(feed("second")); return () => {}; },
      respond: async ({ previewId, response }) => { answers.push(previewId + ":" + response); },
    }));
    await act(async () => previousFeed(feed("old-host")));
    await act(async () => previous.click());
    expect(answers).toEqual([]);
    await act(async () => review().click());
    expect(answers).toEqual(["second:seen"]);
    expect(scope).toBe("");
    await act(async () => publish(feed("third", false)));
    expect(host.querySelector("output")?.textContent).toBe("0");
    await act(async () => publish(feed("third")));
    expect(host.querySelector("output")?.textContent).toBe("1");
    expect(answers).toEqual(["second:seen"]);
  });

  it("says why an artifact did not open", async () => {
    const client = { command: vi.fn(async () => ({ type: "command_result", reqId: "r", ok: false })) } as unknown as HostClient;
    const frame = await mount(<ArtifactFrame client={client} artifact={{ artifactId: "a", machine: null }} version={1} title="Chart" storage={false} />);
    await act(async () => { await Promise.resolve(); });
    expect(frame.querySelector("[data-artifact-frame-error]")?.textContent).toBe("아티팩트를 열지 못했어요.");
  });

  it("announces sidebar visibility changes in the polite live region", () => {
    vi.useFakeTimers();
    try {
      announceSidebarVisibility(false);
      vi.runAllTimers();
      expect(document.getElementById("workspace-visibility-alerts")?.textContent).toBe("사이드바를 숨겼어요");
    } finally { vi.useRealTimers(); }
  });

  it("keeps the host's own detail after a translated clone reason", () => {
    expect(formatCloneFailureMessage("invalid_url", "bad scheme")).toBe("저장소 URL이 올바르지 않아요: bad scheme");
    setWebLocaleForTest("en");
    expect(formatCloneFailureMessage("invalid_url", "bad scheme")).toBe("Invalid repository URL: bad scheme");
    expect(formatCloneProgress({ stage: "connecting", percent: 5, detail: "1 MiB/s", stalled: false })).toBe("Connecting · 5% · 1 MiB/s");
  });

  it("titles notifications, one sentence per kind", () => {
    expect(threadNotificationTitle("completion", null)).toBe("스레드가 완료됐어요");
    expect(threadNotificationTitle("input", "approval")).toBe("승인 필요");
    expect(botAttentionTitle("Goat", "question")).toBe("Goat이(가) 질문했어요");
    expect(resultsNotificationTitle(3, 1, 2)).toBe("스레드 3개 완료, 1개 실패, 2개 사용 한도 도달");
    expect(resultsNotificationBody(["a", "b", "c", "d", "e"])).toBe("a, b, c 외 2개");
    setWebLocaleForTest("en");
    expect(resultsNotificationTitle(3, 1, 2)).toBe("3 threads finished, 1 failed, 2 hit a usage limit");
    expect(resultsNotificationTitle(1, 0, 0)).toBe("1 thread finished");
    expect(resultsNotificationTitle(0, 1, 1)).toBe("1 thread failed, 1 hit a usage limit");
    expect(resultsNotificationTitle(0, 0, 2)).toBe("2 threads hit a usage limit");
    expect(resultsNotificationBody(["a", "b", "c", "d"])).toBe("a, b, c and 1 more");
    expect(botAttentionTitle("Goat", "sign_in")).toBe("Goat needs you to sign in");
  });

  it("keeps the clipboard's English sentence and both terminal questions as they were", async () => {
    await confirmTerminalClose(["zsh"]);
    expect(confirm.mock.calls.at(-1)?.[0]).toBe('터미널 "zsh"을(를) 닫을까요?\n실행 중인 프로세스가 중지되고 기록이 지워져요.');
    setWebLocaleForTest("en");
    expect(new ClipboardWriteError({ target: "branch name", cause: null }).message).toBe("Failed to copy branch name to the clipboard.");
    await confirmTerminalClose(["zsh", "vim"]);
    expect(confirm.mock.calls.at(-1)?.[0]).toBe('Close 2 terminals?\nThis stops their running processes and clears their histories: "zsh", "vim".');
  });
});
