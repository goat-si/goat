// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { ThreadId } from "@goat2/contracts";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client";
import { TERMINAL_INPUT_OVERFLOW } from "../host/wire";
import type { ConnectionState, Transport } from "../host/transport";
import { memoryStorage } from "../host/outbox";
import { demoWorld, withProjectScripts } from "../host/demoWorld";
import { HostProvider } from "../host/HostProvider";
import { threadKey } from "../host/threadIdentity";
import { WORKTREE_PREPARING_REASON } from "../host/threadCwd";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { useRightPanelStore } from "../rightPanelStore";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { V1FilesSurface } from "../files/V1FilesSurface";
import { getForgePort } from "../forge/forgePort";
import { V1GitActionsControl } from "../forge/V1GitActionsControl";
import { V1ThreadPrChip } from "../forge/V1ThreadPrChip";
import { __resetNewThreadDraftForTests, targetNewThreadMachine } from "../newThreadDraft";
import { useComposerTriggerSources } from "../composer/useComposerTriggerSources";
import { ThreadProjectScriptsControl } from "../terminal/ThreadProjectScriptsControl";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../V1Boundary";
import { V1ThreadTerminal } from "../V1ThreadTerminal";
import { threadRefOf } from "../terminal/projectScriptRun";
import { openThreadTuiInDrawer } from "../terminal/tuiHandoff";
import { rightPanelThreadRef, V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../i18n";

/** The thread's project scripts as a thread header shows them: the control in its v1 boundary and atom registry. */
function ProjectScripts({ threadId, cwd }: { readonly threadId: string; readonly cwd: string }) {
  return (
    <V1Boundary data-project-scripts="" style={{ display: "contents" }}>
      <AppAtomRegistryProvider>
        <ThreadProjectScriptsControl threadId={threadId} cwd={cwd} displayMode="toolbar" />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

class ScriptedTransport implements Transport {
  state: ConnectionState = "closed";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(frame: HostFrame) => void>();
  private stateCbs = new Set<(state: ConnectionState) => void>();
  private handler: ((frame: ClientFrame, emit: (frame: HostFrame) => void) => void) | undefined;

  constructor(handler?: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void) {
    this.handler = handler;
  }

  send(frame: ClientFrame) {
    this.sent.push(frame);
    this.handler?.(frame, (reply) => this.emit(reply));
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (state: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
}

const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
const remoteCard: ThreadCard = { ...base, id: "remote-thread", machine, engine: { ...base.engine, cwd: "/repo" } };
const remoteKey = threadKey(remoteCard.id, machine);
const remoteCards = { [remoteKey]: remoteCard };

function makeClient(
  cards: Record<string, ThreadCard>,
  handler?: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void,
  options?: { readonly hostStatus?: Record<string, unknown> | null },
) {
  const hostStatus = options?.hostStatus === undefined ? { forge: true, remotePanels: true } : options.hostStatus;
  const transport = new ScriptedTransport((frame, emit) => {
    if (frame.type === "subscribe_host_status" && hostStatus !== null) {
      emit({
        type: "host_status",
        subId: frame.subId,
        ...hostStatus,
      } as unknown as HostFrame);
    }
    handler?.(frame, emit);
  });
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards, bots: {}, lines: {} }), save: () => {} },
    demo: "test",
  });
  transport.open();
  return { client, transport };
}

afterEach(() => {
  __resetNewThreadDraftForTests();
  useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
  useTerminalUiStateStore.setState({ terminalUiStateByThreadKey: {} });
});

describe("HostClient remote panel frame routing", () => {
  it("routes all Files, Terminal, and Git/VCS/Forge frames with raw threadId and machine", async () => {
    const { client, transport } = makeClient(remoteCards, (frame, emit) => {
      if (frame.type === "vcs_diff") {
        queueMicrotask(() =>
          emit({
            type: "vcs_diff",
            reqId: frame.reqId,
            threadId: frame.threadId,
            machine,
            diff: { scope: "working_tree", state: "ready", files: [], totals: { files: 0, additions: 0, deletions: 0 } },
          } as unknown as HostFrame),
        );
        return;
      }
      if (frame.type === "vcs_patch") {
        queueMicrotask(() =>
          emit({
            type: "vcs_patch",
            reqId: frame.reqId,
            threadId: frame.threadId,
            machine,
            patch: { from: "a", to: "b", patch: "", truncated: false },
          } as unknown as HostFrame),
        );
        return;
      }
      if (frame.type === "vcs_diff_file_contents") {
        queueMicrotask(() =>
          emit({
            type: "vcs_diff_file_contents",
            reqId: frame.reqId,
            threadId: frame.threadId,
            machine,
            contents: { oldContents: "a\n", newContents: "b\n" },
          } as unknown as HostFrame),
        );
        return;
      }
      if ("reqId" in frame) {
        if (frame.type === "terminal_list") {
          queueMicrotask(() =>
            emit({
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: {
                terminals: [{ terminalId: "term-remote-1", threadId: "remote-thread", cwd: "/repo", title: "zsh", cols: 80, rows: 24, live: true }],
              },
            } as unknown as HostFrame),
          );
          return;
        }
        if (frame.type === "terminal_open" || frame.type === "terminal_open_tui" || frame.type === "terminal_restart") {
          queueMicrotask(() =>
            emit({
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: {
                terminal: {
                  terminalId: frame.type === "terminal_restart" ? "term-remote-2" : "term-remote-opened",
                  threadId: "remote-thread",
                  cwd: "/repo",
                  title: "zsh",
                  cols: 80,
                  rows: 24,
                  live: true,
                },
              },
            } as unknown as HostFrame),
          );
          return;
        }
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} } as unknown as HostFrame));
      }
    });

    try {
      // Files frames ALWAYS include threadId + machine even when workspaceFilesThreadScope is false.
      await client.workspaceListEntries("/repo", "", { threadId: remoteKey });
      await client.workspaceReadFile({ cwd: "/repo", relativePath: "a.ts", threadId: remoteCard.id });
      await client.workspaceWriteFile({ cwd: "/repo", relativePath: "a.ts", contents: "x", threadId: remoteKey });
      await client.workspaceGitStatus("/repo", { threadId: remoteCard.id });
      await client.workspaceSearchEntries({ cwd: "/repo", query: "a", limit: 10 }, { threadId: remoteKey });
      await client.workspaceSearchContents({ cwd: "/repo", query: "a", limit: 10, caseSensitive: false, wholeWord: false, useRegex: false }, { threadId: remoteCard.id });
      // Binary previews of another machine are refused by the host's forwarding layer (goat2-host-ws remote_panel/stream.rs
      // WorkspaceAssetUrl), so the client refuses with the reason instead of sending (REMOTE_THREAD_OPS).
      const asset = await client.workspaceAssetUrl("/repo", "img.png", { threadId: remoteKey });
      expect(asset).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
      const wsWatch = client.watchWorkspace("/repo", [""], () => {}, { threadId: remoteCard.id });
      wsWatch.update(["", "src"]);
      wsWatch.close();

      expect(transport.sent.some((f) => f.type === "workspace_asset_url")).toBe(false);
      for (const type of [
        "workspace_list_entries",
        "workspace_read_file",
        "workspace_write_file",
        "workspace_git_status",
        "workspace_search_entries",
        "workspace_search_contents",
        "subscribe_workspace",
      ] as const) {
        const frames = transport.sent.filter((f) => f.type === type);
        expect(frames.length, `expected ${type}`).toBeGreaterThan(0);
        for (const frame of frames) {
          expect(frame).toMatchObject({ threadId: "remote-thread", machine });
        }
      }

      // Terminal frames: terminalList tracks terminalId -> { threadId, machine } for subsequent terminal ops.
      await client.terminalList(remoteKey);
      await client.terminalOpen({ threadId: remoteKey, cwd: "/repo", cols: 80, rows: 24 });
      await client.terminalOpenTui({ threadId: remoteCard.id, cols: 80, rows: 24 });
      const stopTerm = client.watchTerminal("term-remote-1", { cols: 80, rows: 24 }, () => {});
      await client.writeTerminal("term-remote-1", "ls\n");
      client.resizeTerminal("term-remote-1", { cols: 100, rows: 30 });
      await client.terminalClear("term-remote-1");
      await client.terminalRestart("term-remote-1", { cols: 80, rows: 24 });
      // New id from restart inherits remote scope automatically.
      await client.terminalClose("term-remote-2");
      stopTerm();

      for (const type of [
        "terminal_list",
        "terminal_open",
        "terminal_open_tui",
        "subscribe_terminal",
        "terminal_input",
        "terminal_resize",
        "terminal_clear",
        "terminal_restart",
        "terminal_close",
      ] as const) {
        const frame = transport.sent.find((f) => f.type === type);
        expect(frame, `expected ${type}`).toMatchObject({ threadId: "remote-thread", machine });
      }

      // Git / VCS / Forge frames.
      const prRef = { host: "github.com", repository: "org/repo", number: 42 };
      await client.vcsDiff({ threadId: remoteKey, scope: "working_tree" });
      await client.vcsPatch({ threadId: remoteCard.id, from: "a", to: "b", paths: ["a.ts"] });
      await client.vcsDiffFileContents({
        threadId: remoteKey,
        from: "a",
        to: "b",
        oldPath: "a.ts",
        newPath: "a.ts",
        changeType: "change",
      });
      await client.listRefs({ cwd: "/repo", threadId: remoteKey });
      await client.gitStatus({ cwd: "/repo", threadId: remoteCard.id });
      await client.gitRunAction({ cwd: "/repo", action: "commit", threadId: remoteKey });
      await client.gitCreateBranch({ cwd: "/repo", branch: "feat", threadId: remoteCard.id });
      await client.gitCheckoutBranch({ cwd: "/repo", branch: "feat", threadId: remoteKey });
      await client.gitDeleteBranch({ cwd: "/repo", branch: "feat", threadId: remoteCard.id });
      await client.threadPullRequest({ threadId: remoteKey });
      await client.linkThreadPullRequest({ threadId: remoteCard.id, pullRequest: prRef });
      await client.unlinkThreadPullRequest({ threadId: remoteKey, pullRequest: prRef });
      await client.pullRequestList({ cwd: "/repo", state: "open", involvement: "all", limit: 10, threadId: remoteCard.id });
      await client.pullRequestGet({ cwd: "/repo", pullRequest: prRef, threadId: remoteKey });
      await client.forgeProviders({ cwd: "/repo", threadId: remoteCard.id });
      const stopPr = client.subscribePullRequest({ cwd: "/repo", pullRequest: prRef, threadId: remoteKey }, () => {});
      stopPr();

      for (const type of [
        "vcs_diff",
        "vcs_patch",
        "vcs_diff_file_contents",
        "list_refs",
        "git_status",
        "git_run_action",
        "git_create_branch",
        "git_checkout_branch",
        "git_delete_branch",
        "thread_pull_request",
        "link_thread_pull_request",
        "unlink_thread_pull_request",
        "pull_request_list",
        "pull_request_get",
        "forge_providers",
        "subscribe_pull_request",
      ] as const) {
        const frame = transport.sent.find((f) => f.type === type);
        expect(frame, `expected ${type}`).toMatchObject({ threadId: "remote-thread", machine });
      }
    } finally {
      client.close();
    }
  });
});

describe("Remote thread panels and local-only boundaries", () => {
  it("routes remote Files, Git actions, and PR chip to the remote machine and surfaces offline errors clearly", async () => {
    const offlineMessage = "mac-studio is offline or unreachable";
    // The owner host projects the thread's linked PRs onto the card it serves; the chip renders from it (RL-C2, #4592).
    const linkedPr = {
      host: "github.com", repository: "org/repo", number: 42, url: "https://github.com/org/repo/pull/42", state: "open" as const,
      title: "Remote linked PR", headBranch: "feat/remote", baseBranch: "main", isDraft: false,
    };
    const { client, transport } = makeClient({ [remoteKey]: { ...remoteCard, pullRequests: [linkedPr] } }, (frame, emit) => {
      if ("reqId" in frame && (frame.type === "workspace_list_entries" || frame.type === "git_status" || frame.type === "thread_pull_request" || frame.type === "pull_request_get")) {
        queueMicrotask(() =>
          emit({
            type: "command_result",
            reqId: frame.reqId,
            ok: false,
            error: { code: "unavailable", reason: "remote_unreachable", message: offlineMessage, retryable: true },
          } as unknown as HostFrame),
        );
      }
    });

    const box = document.createElement("div");
    document.body.appendChild(box);
    const root = createRoot(box);
    try {
      await act(async () => {
        root.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <V1FilesSurface cwd="/repo" surfaceId="files" threadRef={scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(remoteCard.id))} />
              <V1GitActionsControl threadId={remoteCard.id} gitCwd="/repo" displayMode="panel" />
              <V1ThreadPrChip threadId={remoteCard.id} cwd="/repo" onOpenPullRequest={() => {}} />
            </HostProvider>
          </V1I18n>,
        );
        await new Promise((r) => setTimeout(r, 20));
      });

      expect(transport.sent.find((f) => f.type === "workspace_list_entries")).toMatchObject({ threadId: "remote-thread", machine });
      expect(transport.sent.find((f) => f.type === "workspace_git_status")).toMatchObject({ threadId: "remote-thread", machine });
      expect(transport.sent.find((f) => f.type === "subscribe_workspace")).toMatchObject({ threadId: "remote-thread", machine });
      expect(transport.sent.find((f) => f.type === "git_status")).toMatchObject({ threadId: "remote-thread", machine });
      // The PR chip shows the card's linked PR without a thread_pull_request poll, and its checks read goes to the owner.
      expect(box.querySelector("[data-thread-pr-chip]")?.textContent).toContain("#42");
      expect(transport.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(0);
      await act(async () => {
        box.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click();
        await new Promise((r) => setTimeout(r, 20));
      });
      expect(transport.sent.find((f) => f.type === "pull_request_get")).toMatchObject({ threadId: "remote-thread", machine });

      expect(box.textContent).not.toContain("isn't available yet");
      // Offline error surfaces immediately with Retry button instead of hanging or falling back locally.
      expect(box.textContent).toContain(offlineMessage);
      // Native file drag is disabled on remote threads.
      expect(box.querySelector("[data-files-drag-handle]")).toBeNull();
    } finally {
      act(() => root.unmount());
      client.close();
      box.remove();
    }
  });

  it("routes @file search for a started remote thread while keeping remote new-thread drafts blocked", async () => {
    const root = createRoot(document.createElement("div"));
    const search = vi.fn(async () => ({ entries: [{ path: "remote/readme.md", kind: "file" as const }], truncated: false }));
    const pathSearchPort = { search };
    let result!: ReturnType<typeof useComposerTriggerSources>;

    function StartedHarness() {
      result = useComposerTriggerSources({
        trigger: { kind: "path", query: "file:readme", rangeStart: 0, rangeEnd: 12, pmFrom: 0, pmTo: 12, hasTrailingSpace: false } as unknown as NonNullable<Parameters<typeof useComposerTriggerSources>[0]["trigger"]>,
        cwd: "/repo",
        threadId: remoteCard.id,
        cardsOverride: remoteCards,
        sideChatAvailable: false,
        canFork: false,
        pathSearchPort,
      });
      return null;
    }

    act(() => {
      root.render(createElement(StartedHarness));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 150));
    });
    expect(search).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/repo", query: "readme" }));
    expect(result.items.some((item) => item.kind === "path" && item.path === "remote/readme.md")).toBe(true);

    // Remote new-thread draft (no threadId) stays blocked from local @file search.
    search.mockClear();
    targetNewThreadMachine(machine);
    function DraftHarness() {
      result = useComposerTriggerSources({
        trigger: { kind: "path", query: "file:", rangeStart: 0, rangeEnd: 6, pmFrom: 0, pmTo: 6, hasTrailingSpace: false } as unknown as NonNullable<Parameters<typeof useComposerTriggerSources>[0]["trigger"]>,
        cwd: "/repo",
        threadId: null,
        cardsOverride: {},
        sideChatAvailable: false,
        canFork: false,
        pathSearchPort,
      });
      return null;
    }
    act(() => {
      root.render(createElement(DraftHarness));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 150));
    });
    expect(search).not.toHaveBeenCalled();
    expect(result.items).toEqual([]);
    expect(result.emptyMessage).toBe("File search on mac-studio isn't available yet · Local threads only for now");
    act(() => root.unmount());
  });

  it("keeps Git reads blocked for a remote new-thread draft", async () => {
    const box = document.createElement("div");
    const root = createRoot(box);
    const gitStatus = vi.fn();
    const client = { subscribe: () => () => {}, getSnapshot: () => ({ state: { cards: {} } }), setDocumentHidden: () => {}, gitStatus } as unknown as HostClient;
    targetNewThreadMachine(machine);
    await act(async () =>
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1GitActionsControl draftId="goat2-new-thread" gitCwd="/repo" displayMode="panel" />
        </HostProvider>,
      ),
    );
    expect(box.textContent).toContain("Version control on mac-studio isn't available yet");
    expect(gitStatus).not.toHaveBeenCalled();
    act(() => root.unmount());
  });

  it("routes remote terminal list/open/TUI with machine scope, surfaces offline errors, and keeps local project scripts hidden", async () => {
    const world = withProjectScripts(demoWorld());
    const thread = world.threads["t-copy"]!;
    const card: ThreadCard = { ...thread.card, machine };
    const cachedCards = { [threadKey(card.id, machine)]: card };
    const { client, transport } = makeClient(cachedCards, (frame, emit) => {
      if (frame.type === "terminal_list") {
        queueMicrotask(() =>
          emit({
            type: "command_result",
            reqId: frame.reqId,
            ok: false,
            error: { code: "unavailable", reason: "remote_unreachable", message: "mac-studio is offline or unreachable", retryable: true },
          } as unknown as HostFrame),
        );
      }
    });

    const box = document.createElement("div");
    document.body.append(box);
    const root = createRoot(box);
    const ref = threadRefOf(card.id);
    try {
      await act(async () => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <ProjectScripts threadId={card.id} cwd={card.engine.cwd} />
            <V1ThreadTerminal threadId={card.id} cwd={card.engine.cwd} />
          </HostProvider>,
        );
        useTerminalUiStateStore.getState().setTerminalOpen(ref, true);
        await new Promise((r) => setTimeout(r, 20));
      });

      // Local project scripts stay hidden on remote threads.
      expect(box.querySelectorAll("[data-project-scripts] button")).toHaveLength(0);
      // Terminal routes terminal_list to remote machine and displays offline error.
      expect(transport.sent.find((f) => f.type === "terminal_list")).toMatchObject({ threadId: card.id, machine });
      expect(box.textContent).toContain("mac-studio is offline or unreachable");
      // TUI handoff also propagates the remote offline refusal instead of returning a local-only notice.
      const tuiErr = await openThreadTuiInDrawer(client, card.id);
      expect(tuiErr).toContain("mac-studio is offline or unreachable");
    } finally {
      act(() => root.unmount());
      useTerminalUiStateStore.getState().removeTerminalUiState(ref);
      client.close();
      box.remove();
    }
  });

  it("preserves Lane CS preparing-worktree guard on remote threads in V1ThreadRightPanel", async () => {
    const preparingRemote: ThreadCard = {
      ...remoteCard,
      id: "remote-prep",
      effectiveCwd: undefined as unknown as string,
      workspace: {
        mode: "worktree",
        root: "/repo",
        worktreePath: null,
        branch: null,
        baseRef: "main",
        managed: true,
        preparation: "preparing",
      },
    };
    const { client, transport } = makeClient({ [threadKey(preparingRemote.id, machine)]: preparingRemote });
    const ref = rightPanelThreadRef(preparingRemote.id);
    useRightPanelStore.getState().open(ref, "files");

    const box = document.createElement("div");
    document.body.appendChild(box);
    const root = createRoot(box);
    try {
      await act(async () => {
        root.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <V1ThreadRightPanel threadId={preparingRemote.id} cwd={null} container={null} />
            </HostProvider>
          </V1I18n>,
        );
      });
      expect(box.querySelector('[data-worktree-not-ready="files"]')?.textContent).toBe(WORKTREE_PREPARING_REASON);
      expect(transport.sent.filter((f) => f.type === "workspace_list_entries")).toHaveLength(0);
    } finally {
      act(() => root.unmount());
      client.close();
      box.remove();
    }
  });

  it("keeps colliding local and remote same-ID threads isolated in ThreadMode header and terminal drawer (R1-P1-1)", async () => {
    const localCard: ThreadCard = { ...base, id: "same-id", machine: undefined as unknown as NonNullable<ThreadCard["machine"]>, engine: { ...base.engine, cwd: "/repo" } };
    const remoteSameCard: ThreadCard = { ...base, id: "same-id", machine, engine: { ...base.engine, cwd: "/repo" } };
    const remoteSameKey = threadKey(remoteSameCard.id, machine);
    const collidingCards: Record<string, ThreadCard> = {
      [localCard.id]: localCard,
      [remoteSameKey]: remoteSameCard,
    };
    const { client, transport } = makeClient(collidingCards, (frame, emit) => {
      if (!("reqId" in frame)) return;
      if (frame.type === "terminal_list") {
        queueMicrotask(() =>
          emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { terminals: [] } } as unknown as HostFrame),
        );
        return;
      }
      if (frame.type === "thread_pull_request") {
        queueMicrotask(() =>
          emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as unknown as HostFrame),
        );
        return;
      }
      queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} } as unknown as HostFrame));
    });

    const box = document.createElement("div");
    document.body.appendChild(box);
    const root = createRoot(box);
    const ref = threadRefOf(remoteSameKey);
    try {
      useTerminalUiStateStore.getState().setTerminalOpen(ref, true);
      await act(async () => {
        root.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <ThreadMode
                ui={{ ...DEFAULT_UI, mode: "threads", threadId: remoteSameKey }}
                setUi={() => {}}
                rail={null}
                lights={null}
                stamp={null}
                toggleSidebar={() => {}}
              />
            </HostProvider>
          </V1I18n>,
        );
        await new Promise((r) => setTimeout(r, 30));
      });

      const gitStatusFrames = transport.sent.filter((f) => f.type === "git_status");
      const prFrames = transport.sent.filter((f) => f.type === "thread_pull_request");
      const termListFrames = transport.sent.filter((f) => f.type === "terminal_list");

      // Git controls no longer mount in the header; the details card reads the remote thread's git and PRs on its
      // owner (lane goat2_right_panel_git_pr S2), so every such frame must name the remote machine, never the local one.
      expect(termListFrames.length).toBeGreaterThan(0);

      for (const frame of [...gitStatusFrames, ...prFrames, ...termListFrames]) {
        expect(frame).toMatchObject({ threadId: "same-id", machine });
      }
    } finally {
      act(() => root.unmount());
      useTerminalUiStateStore.getState().removeTerminalUiState(ref);
      client.close();
      box.remove();
    }
  });

  it("blocks every outbound remote panel frame until host_status.remotePanels is true (R1-P1-2)", async () => {
    const { client, transport } = makeClient(
      remoteCards,
      (frame, emit) => {
        if ("reqId" in frame && frame.type === "list_refs") {
          queueMicrotask(() =>
            emit({
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: { listRefs: { isRepo: true, refs: [] } },
            } as unknown as HostFrame),
          );
        }
      },
      { hostStatus: { forge: true } },
    );

    try {
      const prRef = { host: "github.com", repository: "org/repo", number: 42 };
      const results = await Promise.all([
        client.workspaceListEntries("/repo", "", { threadId: remoteKey }),
        client.workspaceReadFile({ cwd: "/repo", relativePath: "a.ts", threadId: remoteKey }),
        client.workspaceWriteFile({ cwd: "/repo", relativePath: "a.ts", contents: "x", threadId: remoteKey }),
        client.terminalList(remoteKey),
        client.terminalOpen({ threadId: remoteKey, cwd: "/repo", cols: 80, rows: 24 }),
        client.terminalOpenTui({ threadId: remoteKey, cols: 80, rows: 24 }),
        client.gitStatus({ cwd: "/repo", threadId: remoteKey }),
        client.threadPullRequest({ threadId: remoteKey }),
        client.pullRequestGet({ cwd: "/repo", pullRequest: prRef, threadId: remoteKey }),
      ]);
      for (const r of results) {
        expect(r.ok).toBe(false);
        expect(r.error?.reason).toBe("remote_outdated");
      }

      await expect(client.vcsDiff({ threadId: remoteKey, scope: "working_tree" })).rejects.toThrow(/outdated|update/i);

      const watchErrors: string[] = [];
      const wsWatch = client.watchWorkspace(
        "/repo",
        [""],
        (frame) => {
          if (frame.type === "error") watchErrors.push(frame.code);
        },
        { threadId: remoteKey },
      );
      const stopTerm = client.watchTerminal(
        "term-remote-1",
        { cols: 80, rows: 24 },
        (frame) => {
          if (frame.type === "error") watchErrors.push(frame.code);
        },
        { threadId: remoteKey },
      );
      const stopPr = client.subscribePullRequest(
        { cwd: "/repo", pullRequest: prRef, threadId: remoteKey },
        () => {},
        (err) => watchErrors.push(err.code),
      );
      await expect(client.writeTerminal("term-remote-1", "echo hi\n", { threadId: remoteKey })).rejects.toThrow(/older GOAT 2|outdated/i);
      expect(() => client.resizeTerminal("term-remote-1", { cols: 100, rows: 30 }, { threadId: remoteKey })).toThrow(/older GOAT 2|outdated/i);

      expect(watchErrors).toEqual(["remote_outdated", "remote_outdated", "remote_outdated"]);
      wsWatch.close();
      stopTerm();
      stopPr();

      const forbiddenTypes = new Set([
        "workspace_list_entries",
        "workspace_read_file",
        "workspace_write_file",
        "subscribe_workspace",
        "terminal_list",
        "terminal_open",
        "terminal_open_tui",
        "subscribe_terminal",
        "terminal_input",
        "terminal_resize",
        "git_status",
        "vcs_diff",
        "thread_pull_request",
        "pull_request_get",
        "subscribe_pull_request",
      ]);
      expect(transport.sent.filter((f) => forbiddenTypes.has(f.type))).toHaveLength(0);

      // N7 remote worktree base picker (list_refs without threadId) stays allowed via ui_list_refs/1.
      const refsResult = await client.listRefs({ cwd: "/repo", machine });
      expect(refsResult.ok).toBe(true);
      expect(transport.sent.some((f) => f.type === "list_refs")).toBe(true);
    } finally {
      client.close();
    }

    // Deferred remote watches wait while host_status is pending and subscribe once remotePanels: true arrives.
    const deferred = makeClient(remoteCards, undefined, { hostStatus: null });
    try {
      const wsWatch = deferred.client.watchWorkspace("/repo", [""], () => {}, { threadId: remoteKey });
      const stopPr = deferred.client.subscribePullRequest(
        { cwd: "/repo", pullRequest: { host: "github.com", repository: "org/repo", number: 42 }, threadId: remoteKey },
        () => {},
      );
      expect(deferred.transport.sent.filter((f) => f.type === "subscribe_workspace" || f.type === "subscribe_pull_request")).toHaveLength(0);

      const statusSub = deferred.transport.sent.find((f) => f.type === "subscribe_host_status");
      expect(statusSub && statusSub.type === "subscribe_host_status").toBe(true);
      if (statusSub && statusSub.type === "subscribe_host_status") {
        deferred.transport.emit({
          type: "host_status",
          subId: statusSub.subId,
          forge: true,
          remotePanels: true,
        } as unknown as HostFrame);
      }
      expect(deferred.transport.sent.find((f) => f.type === "subscribe_workspace")).toMatchObject({ threadId: "remote-thread", machine });
      expect(deferred.transport.sent.find((f) => f.type === "subscribe_pull_request")).toMatchObject({ threadId: "remote-thread", machine });
      wsWatch.close();
      stopPr();
    } finally {
      deferred.client.close();
    }
  });

  it("isolates ForgePort PR caches across machines and passes threadId from V1ThreadPrChip popover (R1-P2-1)", async () => {
    const localCard: ThreadCard = { ...base, id: "same-id", machine: undefined as unknown as NonNullable<ThreadCard["machine"]>, engine: { ...base.engine, cwd: "/repo" } };
    const prRef = { host: "github.com", repository: "org/repo", number: 42 };
    const makeSummary = (title: string, ref = prRef) => ({
      ...ref,
      provider: "github" as const,
      title,
      url: `https://github.com/org/repo/pull/${ref.number}`,
      state: "open" as const,
      isDraft: false,
      headBranch: "feat/test",
      baseBranch: "main",
      author: "dev",
      updatedAt: "2026-12-03T00:00:00Z",
    });
    // The owner host projects the linked PR onto the remote card; the chip renders from it (RL-C2, #4592).
    const remoteSameCard: ThreadCard = {
      ...base, id: "same-id", machine, engine: { ...base.engine, cwd: "/repo" }, pullRequests: [makeSummary("Remote PR #42")],
    };
    const remoteSameKey = threadKey(remoteSameCard.id, machine);
    const makeDetail = (title: string, ref = prRef) => ({
      summary: makeSummary(title, ref),
      body: "",
      checks: [],
      reviewDecision: "approved" as const,
      mergeable: "mergeable" as const,
      additions: 1,
      deletions: 0,
      changedFiles: 1,
      commentsCount: 0,
      commitsCount: 1,
    });

    const { client, transport } = makeClient(
      { [localCard.id]: localCard, [remoteSameKey]: remoteSameCard },
      (frame, emit) => {
        if (!("reqId" in frame)) return;
        const isRemote = "machine" in frame && Boolean(frame.machine);
        if (frame.type === "pull_request_get") {
          const ref = frame.pullRequest;
          const title = isRemote ? `Remote PR #${ref.number}` : `Local PR #${ref.number}`;
          queueMicrotask(() =>
            emit({
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: { pullRequest: makeSummary(title, ref), pullRequestDetail: makeDetail(title, ref) },
            } as unknown as HostFrame),
          );
          return;
        }
        if (frame.type === "thread_pull_request") {
          const title = isRemote ? "Remote PR #42" : "Local PR #42";
          queueMicrotask(() =>
            emit({
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: { threadPullRequest: { pullRequest: makeSummary(title) } },
            } as unknown as HostFrame),
          );
        }
      },
    );

    const box = document.createElement("div");
    document.body.appendChild(box);
    const root = createRoot(box);
    const port = getForgePort(client);
    const unsubPort = port.subscribe(() => {});
    try {
      // Opening V1ThreadPrChip popover must pass threadId so pull_request_get routes with machine (uncached path).
      await act(async () => {
        root.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <V1ThreadPrChip threadId={remoteSameKey} cwd="/repo" onOpenPullRequest={() => {}} />
            </HostProvider>
          </V1I18n>,
        );
        await new Promise((r) => setTimeout(r, 20));
      });
      const trigger = box.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
      expect(trigger).not.toBeNull();
      await act(async () => {
        trigger?.click();
        await new Promise((r) => setTimeout(r, 20));
      });
      const prGetFrames = transport.sent.filter((f) => f.type === "pull_request_get");
      expect(prGetFrames.length).toBeGreaterThan(0);
      expect(prGetFrames[0]).toMatchObject({ threadId: "same-id", machine });

      // Local and remote PR caches stay isolated for the exact same PR ref and cwd.
      const localPr = await port.getPullRequest({ cwd: "/repo", pullRequest: prRef, includeDetail: true, threadId: localCard.id });
      const remotePr = await port.getPullRequest({ cwd: "/repo", pullRequest: prRef, includeDetail: true, threadId: remoteSameKey });
      expect(localPr.summary.title).toBe("Local PR #42");
      expect(remotePr.summary.title).toBe("Remote PR #42");
      // Second call for local must still return the isolated local cache entry, never the remote one.
      const localPrCached = await port.getPullRequest({ cwd: "/repo", pullRequest: prRef, includeDetail: true, threadId: localCard.id });
      expect(localPrCached.summary.title).toBe("Local PR #42");

      // Opening an unlinked PR (#99) via getPullRequest must NOT insert it into the thread's linked PR cache (R2-P2-1).
      const unlinkedRef = { host: "github.com", repository: "org/repo", number: 99 };
      const unlinkedPr = await port.getPullRequest({
        cwd: "/repo",
        pullRequest: unlinkedRef,
        includeDetail: true,
        threadId: remoteSameKey,
      });
      expect(unlinkedPr.summary.number).toBe(99);
      const threadPrAfter = await port.getThreadPullRequest({ threadId: remoteSameKey });
      expect(threadPrAfter.pullRequest?.number).toBe(42);
      expect(threadPrAfter.pullRequests?.map((pr) => pr.number) ?? [42]).toEqual([42]);
    } finally {
      unsubPort();
      act(() => root.unmount());
      client.close();
      box.remove();
    }
  });

  it("resumes mounted remote terminal watch with preserved cursor after browser-to-host reconnect (R2-P1-2)", async () => {
    let emitStatusOnSubscribe = true;
    const { client, transport } = makeClient(
      remoteCards,
      (frame, emit) => {
        if (frame.type === "subscribe_host_status" && emitStatusOnSubscribe) {
          emit({ type: "host_status", subId: frame.subId, forge: true, remotePanels: true } as unknown as HostFrame);
        }
      },
      { hostStatus: null },
    );

    const received: unknown[] = [];
    const stop = client.watchTerminal(
      "term-remote-1",
      { cols: 80, rows: 24 },
      (frame) => received.push(frame),
      { threadId: remoteKey },
    );
    try {
      const firstSub = transport.sent.find((f) => f.type === "subscribe_terminal");
      expect(firstSub && firstSub.type === "subscribe_terminal").toBe(true);
      if (!firstSub || firstSub.type !== "subscribe_terminal") return;

      transport.emit({
        type: "terminal_output",
        subId: firstSub.subId,
        terminalId: "term-remote-1",
        data: "hello",
        cursor: { epoch: 1, offset: 42 },
      } as unknown as HostFrame);

      // Simulate browser-to-host disconnect and reconnect where host_status arrives asynchronously.
      emitStatusOnSubscribe = false;
      transport.sent.length = 0;
      transport.close();
      transport.open();

      // Before host_status.remotePanels arrives, zero remote subscribe_terminal frames are sent.
      expect(transport.sent.filter((f) => f.type === "subscribe_terminal")).toHaveLength(0);

      const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status");
      expect(statusSub && statusSub.type === "subscribe_host_status").toBe(true);
      if (!statusSub || statusSub.type !== "subscribe_host_status") return;

      transport.emit({
        type: "host_status",
        subId: statusSub.subId,
        forge: true,
        remotePanels: true,
      } as unknown as HostFrame);

      const resumedSub = transport.sent.find((f) => f.type === "subscribe_terminal");
      expect(resumedSub).toMatchObject({
        type: "subscribe_terminal",
        terminalId: "term-remote-1",
        after: { epoch: 1, offset: 42 },
        threadId: "remote-thread",
        machine,
      });
      if (!resumedSub || resumedSub.type !== "subscribe_terminal") return;
      expect(resumedSub.subId).not.toBe(firstSub.subId);

      transport.emit({
        type: "terminal_output",
        subId: resumedSub.subId,
        terminalId: "term-remote-1",
        data: "world",
        cursor: { epoch: 1, offset: 47 },
      } as unknown as HostFrame);
      expect(received).toHaveLength(2);
    } finally {
      stop();
      client.close();
    }
  });

  it("cancels remote paste and resubscribes from cursor on TERMINAL_INPUT_OVERFLOW (R2-P1-5)", async () => {
    const { client, transport } = makeClient(remoteCards);
    const errors: string[] = [];
    const stop = client.watchTerminal(
      "term-remote-1",
      { cols: 80, rows: 24 },
      (frame) => {
        if (frame.type === "error") errors.push(frame.message);
      },
      { threadId: remoteKey },
    );
    try {
      const firstSub = transport.sent.find((f) => f.type === "subscribe_terminal");
      expect(firstSub && firstSub.type === "subscribe_terminal").toBe(true);
      if (!firstSub || firstSub.type !== "subscribe_terminal") return;
      transport.emit({
        type: "terminal_output",
        subId: firstSub.subId,
        terminalId: "term-remote-1",
        data: "prompt$ ",
        cursor: { epoch: 2, offset: 8 },
      } as unknown as HostFrame);

      transport.sent.length = 0;
      // Large multi-chunk paste (> 16 KiB) so writeTerminal yields between chunks.
      const pastePromise = client.writeTerminal("term-remote-1", `${"x".repeat(40_000)}\n`, { threadId: remoteKey });
      transport.emit({
        type: "error",
        code: "terminal_error",
        message: `term-remote-1${TERMINAL_INPUT_OVERFLOW}`,
      } as unknown as HostFrame);
      await pastePromise;

      expect(errors).toEqual([`term-remote-1${TERMINAL_INPUT_OVERFLOW}`]);
      // Remaining paste chunks (including trailing newline) must not be sent after overflow.
      const inputs = transport.sent.filter((f) => f.type === "terminal_input");
      expect(inputs.some((f) => f.type === "terminal_input" && f.data.endsWith("\n"))).toBe(false);
      // Browser auto-resubscribes from preserved output cursor with machine scope.
      const resub = transport.sent.find((f) => f.type === "subscribe_terminal");
      expect(resub).toMatchObject({
        type: "subscribe_terminal",
        terminalId: "term-remote-1",
        after: { epoch: 2, offset: 8 },
        threadId: "remote-thread",
        machine,
      });
    } finally {
      stop();
      client.close();
    }
  });
});
