// P1-I18N-03 (devlog 2026-12-16-onboarding-corpus-audit): GOAT 1's lifted New Thread toolbar pieces (BranchToolbar's
// run context menu, ProjectScriptsControl, the local machine label) and the sidebar row's drop and sweep badges read
// GOAT 2's catalog, so a Korean window shows them in Korean. Real Chromium, Light and Dark, with screenshots for the PR.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { EnvironmentId, ProjectId, type ProjectScript } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { BranchToolbar } from "./BranchToolbar";
import ProjectScriptsControl from "./ProjectScriptsControl";
import { SidebarThreadRow, type SidebarSweepAction } from "./sidebar/SidebarThreadRow";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "../environment";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { whenLocaleReady } from "../i18n/runtime";
import { getClientSettings, updateClientSettings } from "../hooks/useSettings";
import { __resetNewThreadDraftForTests, setGoat2HostProjects } from "../newThreadDraft";
import { cardShell } from "../sidebar/cardShell.ts";
import { V1Boundary } from "../V1Boundary";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const PROJECT = ProjectId.make("repo");
const STUDIO = EnvironmentId.make("studio");
const SCRIPT = { id: "dev", name: "Dev server", command: "pnpm dev", icon: "play", runOnWorktreeCreate: false } as unknown as ProjectScript;
const noop = () => {};
const done = async () => ({ ok: true }) as never;

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let savedLanguage: string | null = null;
afterEach(async () => {
  if (root) act(() => root!.unmount());
  root = null;
  host?.remove();
  host = null;
  document.documentElement.classList.remove("dark");
  setWebLocaleForTest(null);
  if (savedLanguage !== null) await updateClientSettings({ language: savedLanguage } as never);
  savedLanguage = null;
  setGoat2HostProjects([]);
  __resetNewThreadDraftForTests();
});

async function korean(theme: "light" | "dark") {
  setWebLocaleForTest("ko");
  await loadWebLocale("ko");
  // GOAT 1's own strings (gt) follow the Language setting, as in the app.
  savedLanguage = getClientSettings().language;
  await updateClientSettings({ language: "ko" } as never);
  await whenLocaleReady();
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.style.colorScheme = theme;
  document.body.style.margin = "0";
  document.body.style.background = "var(--goat2-canvas)";
}

function mount(node: React.ReactNode, width: number) {
  host = document.createElement("div");
  host.style.cssText = "width:" + width + "px;padding:20px;box-sizing:border-box;background:var(--goat2-canvas);color:var(--goat2-ink)";
  document.body.append(host);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const r = createRoot(host);
  root = r;
  act(() => r.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-16T09:00:00Z") }}><V1Boundary>{node}</V1Boundary></HostProvider>));
  return host;
}

function card(id: string, title: string): ThreadCard {
  return {
    id, kind: "user", botId: null, title, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/Users/dev/goat2" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-16T08:59:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
  } as unknown as ThreadCard;
}

function Row({ thread, sweep }: { readonly thread: ThreadCard; readonly sweep: SidebarSweepAction }) {
  const shell = cardShell(thread as never, { [thread.id]: thread } as never)!;
  return (
    <SidebarThreadRow
      thread={shell as never} openSubagent={null} childAttention={undefined}
      onOpenDelegatedChild={noop} onStopDelegatedChild={noop} onDelegatedChildContextMenu={noop} isStoppingOpenSubagent={false}
      variant="slim" variantAction={sweep === "unsnooze" ? "unsnooze" : sweep === "unsettle" ? "unsettle" : "settle"}
      settlementSupported snoozeSupported pinningSupported isPinned={false}
      dropVerb={null} dragOverPinned={false} sweepAction={sweep} snoozeWakeLabelText={null} wokeAt={null}
      isActive={false} isRouteThread={false} readOpensPullRequestsInRightPanel={() => false} jumpLabel={null}
      currentEnvironmentId={GOAT2_ENVIRONMENT_ID} environmentLabel={null} environmentHueClassName="" environmentMachine="server"
      project={null} projectDisplayName={null} providerEntryByInstanceId={new Map()} timestampFormat="locale"
      onThreadClick={noop} onThreadActivate={noop} onStartRename={noop} onRenameTitleChange={noop} onCommitRename={noop}
      onCancelRename={noop} isRenaming={false} renamingTitle="" onContextMenu={noop} onSettle={noop} onActionSweepStart={noop}
      onUnsettle={noop} onSnooze={noop} onUnsnooze={noop} onUnpin={noop} onAcknowledgeWoke={noop}
    />
  );
}

for (const theme of ["light", "dark"] as const) {
  it("shows the New Thread toolbar's run context and project scripts in Korean (" + theme + ")", async () => {
    await korean(theme);
    setGoat2HostProjects([{
      id: "repo", title: "Repo", workspaceRoot: "/Users/dev/repo", defaultModelSelection: null, scripts: [],
      createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z",
    }] as unknown as Parameters<typeof setGoat2HostProjects>[0]);
    const view = mount(
      <div style={{ display: "flex", gap: 24, alignItems: "flex-start" }}>
        <div data-test-toolbar="" style={{ display: "flex", alignItems: "center", gap: 8, width: 380 }}>
          <BranchToolbar
            environmentId={GOAT2_ENVIRONMENT_ID} threadId={"draft" as never} projectId={PROJECT} worktreePath={null}
            isServerThread={false} showGitControls onEnvModeChange={noop} envMode="local" startFromOrigin={false}
            onStartFromOriginChange={noop} envLocked={false} onEnvironmentChange={noop} onAutoEnvironment={noop}
            availableEnvironments={[
              { environmentId: GOAT2_ENVIRONMENT_ID, projectId: PROJECT, label: localMachineLabel("darwin"), isPrimary: true, machine: "laptop" },
              { environmentId: STUDIO, projectId: PROJECT, label: "studio", isPrimary: false, machine: "desktop" },
            ]}
          />
          <ProjectScriptsControl environmentId={GOAT2_ENVIRONMENT_ID} scripts={[SCRIPT]} onRunScript={noop} onAddScript={done} onUpdateScript={done} onDeleteScript={done} />
          <ProjectScriptsControl environmentId={GOAT2_ENVIRONMENT_ID} scripts={[]} onAddScript={done} onUpdateScript={done} onDeleteScript={done} />
        </div>
        <div style={{ width: 260, display: "flex", flexDirection: "column", gap: 4 }}>
          <ProjectScriptsControl displayMode="panel" environmentId={GOAT2_ENVIRONMENT_ID} scripts={[SCRIPT]} onRunScript={noop} onAddScript={done} onUpdateScript={done} onDeleteScript={done} />
          <ProjectScriptsControl displayMode="panel" environmentId={GOAT2_ENVIRONMENT_ID} scripts={[]} onAddScript={done} onUpdateScript={done} onDeleteScript={done} />
        </div>
      </div>,
      720,
    );
    const labelled = (label: string) => view.querySelector('[aria-label="' + label + '"]');
    // GOAT 1's own catalog (gt) loads after the first V1Boundary starts it.
    await act(async () => { await whenLocaleReady(); });
    await expect.poll(() => labelled("Dev server 실행")).not.toBeNull();
    expect(labelled("스크립트 작업")).not.toBeNull();
    expect(labelled("작업 추가")).not.toBeNull();
    expect(labelled("프로젝트 스크립트 추가")?.textContent).toContain("프로젝트 스크립트 추가");
    expect(localMachineLabel("darwin")).toBe("이 Mac");
    expect(localMachineLabel("win32")).toBe("이 PC");

    const trigger = view.querySelector<HTMLElement>("[data-composer-context-control]")!;
    await userEvent.click(trigger);
    const menu = () => document.querySelector<HTMLElement>('[role="menu"]');
    await expect.poll(() => menu()?.textContent ?? "").toContain("실행 위치");
    expect(menu()!.textContent).toContain("자동 분산");
    expect(menu()!.textContent).toContain("이 Mac");
    expect(menu()!.textContent).toContain("작업 공간");
    expect(menu()!.textContent).toContain("새 워크트리");
    expect(menu()!.textContent).not.toMatch(/Run on|Auto balance|This Mac|Workspace|New worktree|Local/);
    expect(view.textContent).toContain("참조 선택");
    expect(view.querySelector("[data-composer-context-control]")?.textContent).toContain("로컬");

    await page.viewport(760, 300);
    await page.screenshot({ path: "../../../../.vitest/korean-new-thread-toolbar-" + theme + ".png" });
  });

  it("shows the sidebar row's drop and sweep badges and row actions in Korean (" + theme + ")", async () => {
    await korean(theme);
    const view = mount(
      <ul data-test-sidebar="" style={{ width: 300, listStyle: "none", margin: 0, padding: 8, background: "var(--goat2-sidebar, var(--goat2-canvas))" }}>
        <Row thread={card("t-1", "릴리스 노트 정리")} sweep="settle" />
        <Row thread={card("t-2", "온보딩 카피 검토")} sweep="unsettle" />
        <Row thread={card("t-3", "주간 리포트")} sweep="unsnooze" />
      </ul>,
      340,
    );
    const badges = () => [...view.querySelectorAll<HTMLElement>("[data-sidebar-drop-verb]")].map((badge) => badge.textContent?.trim());
    await expect.poll(badges).toEqual(["완료로 표시", "다시 열기", "깨우기"]);
    expect(view.textContent).not.toMatch(/Mark done|Reopen|Wake/);

    await page.viewport(360, 220);
    await page.screenshot({ element: view, path: "../../../../.vitest/korean-sidebar-drag-badges-" + theme + ".png" });
  });
}
