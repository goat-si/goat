// @vitest-environment jsdom
// Error messages, toasts and status words of the app shell and data layer follow the interface language.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectCloneSnapshot } from "@goat2/contracts-rs";
import { addProject, type AddProjectDeps } from "./addProject";
import { ArtifactFrame } from "./artifacts/ArtifactFrame.tsx";
import { projectChannelTabs } from "./board/boardPresentation.ts";
import { buildFakeAccountSnapshot, toAccountSessionState } from "./auth/cloudAccountCodec.ts";
import { ProjectCloneToastCoordinator } from "./components/ProjectCloneToastCoordinator";
import { WorktreeCleanupNotice } from "./components/WorktreeCleanupNotice";
import { toastManager } from "./components/ui/toast";
import { editorLabelForPlatform } from "./editorLabels";
import { machineScopedClient } from "./host/machineScopedClient.ts";
import type { HostClient } from "./host/client.ts";
import { AllHostsOfflineScreen } from "./hosted/AllHostsOfflineScreen.tsx";
import { HostedHostSwitcher } from "./hosted/HostedConnectionPill.tsx";
import { MobileLiteWorkspace } from "./hosted/MobileLiteWorkspace.tsx";
import type { HostedHostEntry } from "./hosted/hostedRuntime.ts";
import { ClipboardWriteError } from "./hooks/useCopyToClipboard";
import { loadWebLocale, setWebLocaleForTest, webT } from "./i18n/index.ts";
import { announceSidebarVisibility } from "./lib/accessibilityAnnouncements.ts";
import { connectionStatusText } from "./lib/environmentConnection.ts";
import { GIT_REVIEW_SCOPES } from "./lib/reviewScopes.ts";
import { machineArrivalLabel, resolveMachineArrival } from "./lib/runOnArrival.ts";
import { confirmTerminalClose } from "./lib/terminalCloseConfirm.ts";
import { childThreadInputsTitle } from "./lib/threadState.ts";
import { botAttentionTitle, resultsNotificationBody, resultsNotificationTitle, threadNotificationTitle } from "./notifications/cards.ts";
import { formatCloneFailureMessage, formatCloneProgress } from "./projectCloneFormatting.ts";
import { useRightPanelStore } from "./rightPanelStore.ts";
import { V1ThreadRightPanel } from "./rightPanel/V1ThreadRightPanel.tsx";
import { V1Boundary } from "./V1Boundary.tsx";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { formatCheckpointTargetLabel } from "./state/checkpointRollback.ts";
import { clearProjectCloneStateForTests, setHostProjectClones } from "./state/projectClones";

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
vi.mock("./state/server", async (original) => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const actual = await original<{ serverEnvironment: object }>();
  const report = Atom.make(AsyncResult.success({ worktreePreview: { id: "p", plannedCount: 3, seenAt: null } }));
  const allowed = Atom.make(true);
  return {
    ...actual,
    serverEnvironment: {
      ...actual.serverEnvironment,
      storageCleanupReport: () => report,
      respondWorktreeCleanupPreview: { label: "respond", permissionAtom: () => allowed, run: async () => AsyncResult.success(undefined) },
    },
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
  clearProjectCloneStateForTests();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const hosts: HostedHostEntry[] = [
  { nodeId: "a", name: "Mac Studio", role: "home", os: "macOS", online: false, lastSeenLabel: "Now", runningThreads: 0, pendingApprovals: 0 },
  { nodeId: "b", name: "Mac mini", role: "child", os: "macOS", online: false, lastSeenLabel: "Offline", runningThreads: 0, pendingApprovals: 0 },
];

describe("app shell and data layer texts in Korean", () => {
  it("shows a clone's progress and failure in the toast", async () => {
    const add = vi.spyOn(toastManager, "add").mockReturnValue("clone");
    const update = vi.spyOn(toastManager, "update").mockImplementation(() => {});
    const clone: ProjectCloneSnapshot = { cloneId: "clone-1", projectId: null, remoteUrl: "https://example.com/repo.git", destinationPath: "/work/repo", phase: "running", stage: "receiving", percent: 42, detail: null, stalled: true, error: null, errorReason: null, startedAt: "2026-12-01T00:00:00Z", endedAt: null, sequence: 1 };
    await mount(<ProjectCloneToastCoordinator />);
    await act(async () => setHostProjectClones([clone]));
    expect(add.mock.calls[0]?.[0]).toMatchObject({ title: "repo 복제 중", description: "객체 받는 중 · 42% · 멈춤", actionProps: { children: "취소" } });
    await act(async () => setHostProjectClones([{ ...clone, phase: "failed", errorReason: "timeout", error: "Clone timed out.", sequence: 2 }]));
    expect(update.mock.calls.at(-1)?.[1]).toMatchObject({ title: "repo 복제 실패", description: "복제 시간이 초과됐어요", actionProps: { children: "다시 시도" } });
  });

  it("announces a planned worktree cleanup", async () => {
    const add = vi.spyOn(toastManager, "add").mockReturnValue("cleanup");
    await mount(<WorktreeCleanupNotice />);
    expect(add.mock.calls[0]?.[0]).toMatchObject({ title: "GOAT이 워크트리 3개를 정리할 예정이에요", actionProps: { children: "열기" } });
  });

  it("keeps the host's own detail after a translated clone reason", () => {
    expect(formatCloneFailureMessage("invalid_url", "bad scheme")).toBe("저장소 URL이 올바르지 않아요: bad scheme");
    setWebLocaleForTest("en");
    expect(formatCloneFailureMessage("invalid_url", "bad scheme")).toBe("Invalid repository URL: bad scheme");
    expect(formatCloneProgress({ stage: "connecting", percent: 5, detail: "1 MiB/s", stalled: false })).toBe("Connecting · 5% · 1 MiB/s");
  });

  it("says when a hosted machine was last seen", async () => {
    const offline = await mount(<AllHostsOfflineScreen hosts={hosts} />);
    expect(offline.textContent).toContain("최근 접속 지금");
    expect(offline.textContent).toContain("최근 접속 오프라인");
    const switcher = await mount(<HostedHostSwitcher hosts={hosts} activeNodeId="a" onSelectNode={() => {}} />);
    act(() => switcher.querySelector<HTMLButtonElement>("[data-hosted-switcher-trigger]")!.click());
    expect(switcher.querySelector("[data-hosted-switcher-menu]")?.textContent).toContain("절전 오프라인");
    const lite = await mount(
      <MobileLiteWorkspace path="offline" relayHost="relay" activeNodeId="a" hosts={hosts} approvals={[]}
        threads={[{ threadId: "t", title: "Notes", hostName: "Mac mini", preview: "Hi", updatedLabel: "Now", status: "running" }]} />,
    );
    expect(lite.querySelector("[data-hosted-mobile-chat]")?.textContent).toContain("지금");
  });

  it("says why an artifact did not open", async () => {
    const client = { command: vi.fn(async () => ({ type: "command_result", reqId: "r", ok: false })) } as unknown as HostClient;
    const frame = await mount(<ArtifactFrame client={client} artifact={{ artifactId: "a", machine: null }} version={1} title="Chart" storage={false} />);
    await act(async () => { await Promise.resolve(); });
    expect(frame.querySelector("[data-artifact-frame-error]")?.textContent).toBe("아티팩트를 열지 못했어요.");
  });

  it("says why a kept right panel tab is empty", async () => {
    vi.stubGlobal("matchMedia", (media: string) => ({ media, matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
    cleanups.push(() => vi.unstubAllGlobals());
    const ref = { environmentId: EnvironmentId.make(GOAT2_ENVIRONMENT_ID), threadId: ThreadId.make("t-panel") };
    useRightPanelStore.getState().openTerminal(ref, "term-1");
    const panel = await mount(<V1Boundary><V1ThreadRightPanel threadId="t-panel" cwd={null} container={document.body} /></V1Boundary>);
    expect(panel.querySelector('[data-unavailable-surface="terminal"]')?.textContent).toBe("터미널은 프로젝트 스레드에서만 사용할 수 있어요.");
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

  it("translates the helpers menus, banners and dialogs read", async () => {
    expect(GIT_REVIEW_SCOPES.staged.title).toBe("스테이징됨");
    expect(connectionStatusText({ phase: "reconnecting", error: null, traceId: null })).toBe("다시 연결하는 중…");
    expect(machineArrivalLabel(resolveMachineArrival({ connected: true, canClone: true, remoteUrl: null, destinationPath: "/w", sshDestination: null, sshBlockedReason: null }))).toBe("복제할 Git 원격 저장소가 없어요");
    expect(childThreadInputsTitle([{ hasPendingApprovals: true }, { hasPendingApprovals: false }])).toBe("하위 에이전트 2개가 확인을 기다려요");
    const account = buildFakeAccountSnapshot("fleet-unified");
    const waiting = toAccountSessionState({ ...account, data: { ...account.data!, earlyAccess: null } });
    expect(waiting).toMatchObject({ status: "signed_in", profile: { plan: { name: "대기 중" } } });
    expect(formatCheckpointTargetLabel(0)).toBe("스레드 시작 시점");
    expect(editorLabelForPlatform("file-manager", "Win32")).toBe("파일 탐색기");
    expect(projectChannelTabs([], [], [], null, webT("inbox.filter.all"))[0]?.label).toBe("전체");
    expect(new ClipboardWriteError({ target: "branch name", cause: null }).message).toBe("클립보드에 복사하지 못했어요.");
    await confirmTerminalClose(["zsh"]);
    expect(confirm.mock.calls.at(-1)?.[0]).toBe('터미널 "zsh"을(를) 닫을까요?\n실행 중인 프로세스가 중지되고 기록이 지워져요.');
    vi.useFakeTimers();
    try {
      announceSidebarVisibility(false);
      vi.runAllTimers();
      expect(document.getElementById("workspace-visibility-alerts")?.textContent).toBe("사이드바를 숨겼어요");
    } finally { vi.useRealTimers(); }
    const scoped = machineScopedClient({ command: vi.fn() } as unknown as HostClient, { nodeId: "n", name: "Studio" }, new Set());
    expect((await scoped.command({ type: "list_bots" })).error?.message).toBe("이 단계는 Studio에서 직접 해야 해요.");
    const toastError = vi.fn();
    await addProject({ pickFolder: undefined, toastError } as unknown as AddProjectDeps);
    expect(toastError).toHaveBeenCalledWith("프로젝트 추가 실패", expect.stringContaining("GOAT 앱이 필요해요"));
  });

  it("keeps the clipboard's English sentence and both terminal questions as they were", async () => {
    setWebLocaleForTest("en");
    expect(new ClipboardWriteError({ target: "branch name", cause: null }).message).toBe("Failed to copy branch name to the clipboard.");
    await confirmTerminalClose(["zsh", "vim"]);
    expect(confirm.mock.calls.at(-1)?.[0]).toBe('Close 2 terminals?\nThis stops their running processes and clears their histories: "zsh", "vim".');
  });
});
