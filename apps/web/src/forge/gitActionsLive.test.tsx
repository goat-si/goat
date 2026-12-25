// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, GitStatusResult, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import {
  setGoat2FilesClient,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
  writeWorkspaceFile,
} from "../files/hostFiles.ts";
import { installForgePort, notifyWorkspaceMutation, type ForgePort } from "./forgePort.ts";
import { GIT_STATUS_RETRY_DELAYS_MS, V1GitActionsControl } from "./V1GitActionsControl.tsx";
import { __resetNewThreadDraftForTests, beginNewThreadDraft, setNewThreadWorkspace } from "../newThreadDraft.ts";

function baseGitStatus(insertions = 100, deletions = 2): GitStatusResult {
  return {
    isRepo: true,
    refName: "goat2_live_parity",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: insertions > 0 || deletions > 0,
    workingTree: {
      rootPath: "/repo",
      files: [{ path: "apps/web/src/App.tsx", insertions, deletions }],
      insertions,
      deletions,
    },
    pr: null,
  };
}

function makePort(getGitStatus: ForgePort["getGitStatus"]): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus,
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async (input) => ({
      action: input.action,
      branch: { status: "skipped_not_requested" },
      commit: { status: "created", commitSha: "abc1234", subject: "test" },
      push: { status: "skipped_not_requested" },
      pr: { status: "skipped_not_requested" },
    }),
    getThreadPullRequest: async () => ({ pullRequest: null }),
    getPullRequest: async () => {
      throw new Error("unused");
    },
    subscribePullRequest: () => () => {},
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  installForgePort(null);
  setGoat2FilesClient(null);
  vi.useRealTimers();
  __resetNewThreadDraftForTests();
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("V1GitActionsControl ChangesAction and live refresh", () => {
  it("runs pull for a behind branch when the host advertises support", async () => {
    const base = makePort(async () => ({ ...baseGitStatus(0, 0), aheadCount: 0, behindCount: 1 }));
    const pullGit = vi.fn(async () => ({ status: "pulled" as const, refName: "main", upstreamRef: "origin/main" }));
    installForgePort({ ...base, supportsGitPull: () => true, pullGit });
    await act(async () => root.render(<V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="panel" /></V1Boundary>));
    await flush();
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Pull");
    expect(button).toBeDefined();
    await act(async () => { button!.click(); });
    await flush();
    expect(pullGit).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/repo", threadId: "t1" }));
  });
  it("offers automatic messages only while the host advertises readiness", async () => {
    installForgePort(makePort(async () => ({ ...baseGitStatus(), behindCount: 1 })));
    let listener: ((status: { gitTextGeneration?: boolean } | null) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof listener) => { listener = callback; return () => {}; } } as unknown as HostClient;
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
    await flush();
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Commit");
    await act(async () => button!.click());
    const message = document.body.querySelector('textarea[aria-label="Commit message"]') as HTMLTextAreaElement;
    expect(message.placeholder).toBe("Describe your changes");
    await act(async () => listener?.({ gitTextGeneration: true }));
    expect(message.placeholder).toBe("Leave empty to auto-generate");
    await act(async () => listener?.(null));
    expect(message.placeholder).toBe("Describe your changes");
  });
  it.each([true, false])("binds status and action to the correct scope (draft=%s)", async (draft) => {
    const read = vi.fn<ForgePort["getGitStatus"]>(async () => ({ ...baseGitStatus(), behindCount: 1 }));
    const base = makePort(read);
    const action = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: action });
    await act(async () => root.render(<V1Boundary><V1GitActionsControl
      activeThreadRef={{ threadId: draft ? "goat2-new-thread" : "real-thread" }}
      {...(draft ? { draftId: "goat2-new-thread" } : {})}
      gitCwd="/repo" displayMode="panel" /> </V1Boundary>));
    await flush();
    expect(read).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/repo", ...(draft ? {} : { threadId: "real-thread" }) }));
    if (draft) expect(read.mock.calls[0]?.[0].threadId).toBeUndefined();
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Commit");
    expect(button).toBeDefined();
    await act(async () => { button!.click(); });
    await flush();
    const message = document.body.querySelector('textarea[aria-label="Commit message"]') as HTMLTextAreaElement;
    expect(message.placeholder).toBe("Describe your changes");
    const submit = [...document.body.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Commit" && item.closest('[role="dialog"]'));
    expect(submit?.disabled).toBe(true);
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(message, "Manual commit");
      message.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { submit!.click(); });
    await flush();
    expect(action).toHaveBeenCalledWith(
      expect.objectContaining({ cwd: "/repo", action: "commit", ...(draft ? { cwdOnlyIntent: "local_draft" } : { threadId: "real-thread" }) }),
      expect.objectContaining({ onProgress: expect.any(Function) }),
    );
    if (draft) expect(action.mock.calls[0]?.[0].threadId).toBeUndefined();
  });

  it("keeps a delayed commit busy and refreshes its status after success", async () => {
    const read = vi.fn<ForgePort["getGitStatus"]>(async () => ({ ...baseGitStatus(), behindCount: 1 }));
    const base = makePort(read);
    let finish!: (value: Awaited<ReturnType<ForgePort["runGitAction"]>>) => void;
    const action = vi.fn<ForgePort["runGitAction"]>(() => new Promise((resolve) => { finish = resolve; }));
    installForgePort({ ...base, runGitAction: action });
    // Text generation ready: the Commit quick action runs directly (without it, it opens the message dialog).
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: (status: { gitTextGeneration?: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; } } as unknown as HostClient;
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
    await flush();
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Commit");
    expect(button).toBeDefined();
    await act(async () => { button!.click(); button!.click(); });
    expect(action).toHaveBeenCalledTimes(1);
    const initialReads = read.mock.calls.length;
    await act(async () => { finish(await base.runGitAction({ cwd: "/repo", action: "commit", threadId: "t1" })); });
    await flush();
    expect(read.mock.calls.length).toBeGreaterThan(initialReads);
  });

  // What the quick action is called for a branch with this status, and the action its dialog sends.
  const COMMIT_ACTIONS = [
    { action: "commit", quick: "Commit", status: { behindCount: 1 }, title: "Commit changes", submit: "Commit", newBranch: "Commit on new branch", help: /Review and confirm your commit/ },
    { action: "commit_push", quick: "Commit & push", status: { pr: { number: 7, title: "Open", url: "https://example.test/7", baseRef: "main", headRef: "goat2_live_parity", state: "open" } }, title: "Commit & push", submit: "Commit & push", newBranch: "Commit & push on new branch", help: /pushed/ },
    { action: "commit_push_pr", quick: "Commit, push & PR", status: {}, title: "Commit, push & PR", submit: "Commit, push & PR", newBranch: "Commit, push & PR on new branch", help: /pushed.*PR is opened/ },
    { action: "commit_push_pr", quick: "Commit, push & MR", status: { sourceControlProvider: { kind: "gitlab", name: "GitLab", baseUrl: "https://gitlab.com" } }, title: "Commit, push & MR", submit: "Commit, push & MR", newBranch: "Commit, push & MR on new branch", help: /pushed.*MR is opened/ },
  ] as const;
  const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');
  const buttonIn = (scope: ParentNode | null, name: string) => [...(scope?.querySelectorAll("button") ?? [])].find((item) => item.textContent?.trim() === name);
  const field = (name: string) => dialog()?.querySelector<HTMLTextAreaElement>(`textarea[aria-label="${name}"]`) ?? null;
  async function type(name: string, value: string) {
    await act(async () => {
      const area = field(name)!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, value);
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  async function show(threadId: string, gitCwd = "/repo") {
    await act(async () => root.render(<V1Boundary><V1GitActionsControl threadId={threadId} gitCwd={gitCwd} displayMode="panel" /></V1Boundary>));
    await flush();
  }
  async function press(scope: ParentNode | null, name: string) {
    const button = buttonIn(scope, name);
    expect(button, name).toBeDefined();
    await act(async () => { button!.click(); });
    await flush();
  }

  it.each(COMMIT_ACTIONS)("names what the commit dialog does for $quick", async ({ action, quick, status, title, submit, newBranch, help }) => {
    const base = makePort(async () => ({ ...baseGitStatus(), ...status }) as GitStatusResult);
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    await show("names-" + quick);
    await press(container, quick);
    expect(dialog()?.querySelector("h2")?.textContent).toBe(title);
    expect(dialog()?.textContent).toMatch(help);
    expect(buttonIn(dialog(), newBranch)).toBeDefined();
    await type("Commit message", "Named");
    if (action === "commit_push_pr") await type("Pull request title", "Named title");
    await press(dialog(), submit);
    expect(run).toHaveBeenCalledWith(expect.objectContaining({ action }), expect.anything());
  });

  it.each([
    { quick: "Commit", status: { ...baseGitStatus(), behindCount: 1 }, needed: "A commit message is needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Commit & push", status: { ...baseGitStatus(), pr: { number: 7, title: "Open", url: "https://example.test/7", baseRef: "main", headRef: "goat2_live_parity", state: "open" } }, needed: "A commit message is needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Commit, push & PR", status: baseGitStatus(), needed: "A commit message and a title are needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Push & create PR", status: baseGitStatus(0, 0), needed: "A title is needed.", promise: "Leave fields blank to auto-generate." },
  ])("promises to write the text of $quick only while the host can, and says what is needed otherwise", async ({ quick, status, needed, promise }) => {
    installForgePort(makePort(async () => status as unknown as GitStatusResult));
    let generation: ((status: { gitTextGeneration?: boolean }) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof generation) => { generation = callback; return () => {}; } } as unknown as HostClient;
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="help" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
    await flush();
    await press(container, quick);
    const submit = () => buttonIn(dialog(), quick === "Push & create PR" ? "Create PR" : quick)!;
    expect(dialog()?.textContent).toContain(needed);
    expect(dialog()?.textContent).not.toContain(promise);
    expect(submit().disabled).toBe(true);
    await act(async () => generation?.({ gitTextGeneration: true }));
    expect(dialog()?.textContent).toContain(promise);
    expect(dialog()?.textContent).not.toContain(needed);
    expect(submit().disabled).toBe(false);
  });

  it("keeps the typed message and title through Escape, Cancel, a failure and a closed card, for this thread and repository only", async () => {
    const base = makePort(async () => baseGitStatus());
    const run = vi.fn(base.runGitAction).mockRejectedValueOnce(new Error("remote said no"));
    installForgePort({ ...base, runGitAction: run });
    const typed = () => [field("Commit message")?.value, field("Pull request title")?.value];
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    await type("Commit message", "My message");
    await type("Pull request title", "My title");
    await act(async () => { dialog()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    await flush();
    expect(field("Commit message")).toBeNull();

    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Cancel");

    // Another thread, and another repository of this thread, start empty.
    for (const [thread, repo] of [["keeps-b", "/repo"], ["keeps-a", "/other"]] as const) {
      await show(thread, repo);
      await press(container, "Commit, push & PR");
      expect(typed(), thread + repo).toEqual(["", ""]);
      await press(dialog(), "Cancel");
    }

    // The details card closes and opens again.
    await act(async () => root.render(null));
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Commit, push & PR");
    expect(run).toHaveBeenCalledTimes(1);

    // The first run failed: the text is still there. The second one succeeds and clears it.
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Commit, push & PR");
    expect(run).toHaveBeenCalledTimes(2);
    expect(run).toHaveBeenLastCalledWith(expect.objectContaining({ commitMessage: "My message", prTitle: "My title" }), expect.anything());
    await act(async () => root.render(null));
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["", ""]);
  });

  it("starts the excluded files fresh when the dialog opens again", async () => {
    const files = ["a.ts", "b.ts"].map((path) => ({ path, insertions: 1, deletions: 0 }));
    const base = makePort(async () => ({ ...baseGitStatus(), behindCount: 1, workingTree: { rootPath: "/repo", files, insertions: 2, deletions: 0 } }));
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    await show("files");
    await press(container, "Commit");
    await type("Commit message", "Only a");
    await press(dialog(), "Edit");
    await act(async () => { dialog()!.querySelector<HTMLElement>('[aria-label="Include b.ts"]')!.click(); });
    expect(dialog()?.textContent).toContain("Excluded");
    await press(dialog(), "Cancel");
    await press(container, "Commit");
    expect(field("Commit message")?.value).toBe("Only a");
    expect(dialog()?.textContent).not.toContain("Excluded");
    await press(dialog(), "Commit");
    expect(run.mock.calls[0]?.[0]).not.toHaveProperty("filePaths");
  });

  it("keeps a new thread's text for that draft only", async () => {
    installForgePort(makePort(async () => ({ ...baseGitStatus(), behindCount: 1 })));
    const draft = async () => {
      await act(async () => root.render(<V1Boundary><V1GitActionsControl activeThreadRef={{ threadId: "goat2-new-thread" }} draftId="goat2-new-thread" gitCwd="/repo" displayMode="panel" /></V1Boundary>));
      await flush();
      await press(container, "Commit");
    };
    await draft();
    await type("Commit message", "From the draft");
    await press(dialog(), "Cancel");
    await draft();
    expect(field("Commit message")?.value).toBe("From the draft");
    await press(dialog(), "Cancel");
    await act(async () => beginNewThreadDraft({ intent: "explicit", machine: null }));
    await draft();
    expect(field("Commit message")?.value).toBe("");
  });

  it("never sends a kept title or description that its dialog does not show", async () => {
    let status: GitStatusResult = { ...baseGitStatus(0, 0) };
    const base = makePort(async () => status);
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    // Without text generation the title is asked for; with it the commit dialog of a base-choosing host hides it.
    let generation: ((status: { gitTextGeneration?: boolean }) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof generation) => { generation = callback; return () => {}; } } as unknown as HostClient;
    const render = async () => {
      await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="hidden" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
      await flush();
    };
    await render();
    await press(container, "Push & create PR");
    await type("Pull request title", "Typed title");
    await type("Pull request description", "Typed description");
    await press(dialog(), "Cancel");
    await press(container, "Push & create PR");
    expect([field("Pull request title")?.value, field("Pull request description")?.value]).toEqual(["Typed title", "Typed description"]);
    await press(dialog(), "Cancel");

    status = { ...baseGitStatus() };
    await act(async () => root.render(null));
    await render();
    await press(container, "Commit, push & PR");
    await type("Commit message", "With a visible description");
    expect(field("Pull request description")?.value).toBe("Typed description");
    await act(async () => generation?.({ gitTextGeneration: true }));
    expect(field("Pull request title")).toBeNull();
    await press(dialog(), "Commit, push & PR");
    const sent = run.mock.calls.at(-1)?.[0];
    expect(sent).not.toHaveProperty("prTitle");
    expect(sent).toMatchObject({ prBody: "Typed description" });
  });

  it("blocks new worktree draft writes and explains why", async () => {
    setNewThreadWorkspace({ envMode: "worktree", worktreePath: null });
    const base = makePort(async () => ({ ...baseGitStatus(), behindCount: 1 }));
    const action = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: action });
    await act(async () => root.render(<V1Boundary><V1GitActionsControl
      activeThreadRef={{ threadId: "goat2-new-thread" }} draftId="goat2-new-thread"
      gitCwd="/repo" displayMode="panel" /></V1Boundary>));
    await flush();
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.trim() === "Commit");
    expect(button?.getAttribute("aria-disabled")).toBe("true");
    expect(button?.getAttribute("aria-label")).toMatch(/start.*worktree thread.*before changing git/i);
    await act(async () => { button?.click(); });
    expect(action).not.toHaveBeenCalled();
  });

  it("offers initialization for a non-repository folder", async () => {
    installForgePort(makePort(async () => ({ ...baseGitStatus(), isRepo: false })));
    await act(async () => root.render(<V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/plain" displayMode="panel" /></V1Boundary>));
    await flush();
    expect(container.textContent).toContain("Initialize Git");
  });

  it.each([false, true])("shows status errors and Retry in panel compact=%s", async (compact) => {
    const read = vi.fn().mockRejectedValueOnce(new Error("status refused")).mockResolvedValue(baseGitStatus());
    const onStatusChange = vi.fn();
    installForgePort(makePort(read));
    await act(async () => root.render(<V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/plain" displayMode="panel" compact={compact} onStatusChange={onStatusChange} /></V1Boundary>));
    await flush();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("status refused");
    expect(container.textContent).toContain("Retry");
    expect(onStatusChange).toHaveBeenLastCalledWith(expect.objectContaining({ enabled: true, error: "status refused", pending: false }));
    await act(async () => { [...container.querySelectorAll("button")].find((button) => button.textContent === "Retry")?.click(); });
    await flush();
    expect(read.mock.calls.filter(([input]) => input.includePr === false)).toHaveLength(2);
    expect(read.mock.calls.filter(([input]) => input.includePr === true)).toHaveLength(1);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(onStatusChange).toHaveBeenLastCalledWith(expect.objectContaining({ status: expect.objectContaining({ isRepo: true }), error: null, pending: false }));
  });

  it("shows unavailable in panel mode and stays hidden in toolbar mode when forge is disabled", async () => {
    installForgePort({ ...makePort(async () => baseGitStatus()), isEnabled: () => false });
    await act(async () => root.render(<V1Boundary><V1GitActionsControl gitCwd="/plain" displayMode="panel" /></V1Boundary>));
    expect(container.textContent).toContain("Version control unavailable");
    await act(async () => root.render(<V1Boundary><V1GitActionsControl gitCwd="/plain" displayMode="toolbar" /></V1Boundary>));
    expect(container.textContent).toBe("");
  });

  it("shows an invalid host response through the real forge port", async () => {
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed", send(frame) { sent.push(frame); },
      onFrame(cb) { frameCb = cb; return () => {}; },
      onState(cb) { stateCb = cb; return () => {}; }, close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/missing-status" displayMode="panel" /></V1Boundary></HostProvider>));
    const subs = sent.filter((frame) => frame.type === "subscribe_host_status");
    expect(subs.length).toBeGreaterThan(0);
    for (const sub of subs) {
      if (sub.type === "subscribe_host_status") await act(async () => { (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame); });
    }
    const request = sent.find((frame) => frame.type === "git_status");
    expect(request?.type).toBe("git_status");
    if (request?.type === "git_status") await act(async () => { (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "command_result", reqId: request.reqId, ok: true, value: {} } as unknown as HostFrame); });
    await flush();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Invalid git_status response from host.");
  });
  it("renders ChangesAction (+N -M) in toolbar and panel modes and invokes onOpenChanges on click", async () => {
    const onOpenChanges = vi.fn();
    installForgePort(makePort(async () => baseGitStatus(100, 2)));

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl
            threadId="t1"
            gitCwd="/repo-changes-action"
            displayMode="toolbar"
            onOpenChanges={onOpenChanges}
          />
        </V1Boundary>,
      );
    });
    await flush();

    const toolbarBtn = container.querySelector<HTMLButtonElement>("[data-changes-action]");
    expect(toolbarBtn).not.toBeNull();
    expect(toolbarBtn?.textContent).toContain("+100");
    expect(toolbarBtn?.textContent).toContain("-2");
    expect(toolbarBtn?.disabled).toBe(false);

    await act(async () => {
      toolbarBtn?.click();
    });
    expect(onOpenChanges).toHaveBeenCalledTimes(1);

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1GitActionsControl
            threadId="t1"
            gitCwd="/repo-changes-action"
            displayMode="panel"
            onOpenChanges={onOpenChanges}
          />
        </V1Boundary>,
      );
    });
    await flush();

    const panelBtn = container.querySelector<HTMLButtonElement>("[data-changes-action]");
    expect(panelBtn).not.toBeNull();
    expect(panelBtn?.textContent).toContain("Changes (Uncommitted)");
    expect(panelBtn?.textContent).toContain("+100");
    expect(panelBtn?.textContent).toContain("-2");
    await act(async () => {
      panelBtn?.click();
    });
    expect(onOpenChanges).toHaveBeenCalledTimes(2);
  });

  it("refreshes git_status live on workspaceMutationId, writeWorkspaceFile, and debounced workspace_changed", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {
          frameCb = null;
        };
      },
      onState(cb) {
        stateCb = cb;
        return () => {
          stateCb = null;
        };
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");
    setGoat2FilesClient(client);

    let insertions = 10;
    let localCalls = 0;
    let prCalls = 0;
    installForgePort(
      makePort(async (input) => {
        if (input.includePr) prCalls += 1;
        else localCalls += 1;
        return baseGitStatus(insertions, 1);
      }),
    );

    const cwd = "/repo-live-git-actions";
    const renderWithMutation = (mutationId: string) => (
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary>
          <V1GitActionsControl
            threadId="t1"
            gitCwd={cwd}
            displayMode="toolbar"
            workspaceMutationId={mutationId}
            onOpenChanges={() => {}}
          />
        </V1Boundary>
      </HostProvider>
    );

    await act(async () => {
      root.render(renderWithMutation("1:run-1"));
    });
    await flush();
    expect(localCalls).toBe(1);
    expect(prCalls).toBe(1);
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+10");

    // 1. workspaceMutationId bump refreshes local git_status and re-checks PR lookup (host-cached 60s)
    insertions = 25;
    await act(async () => {
      root.render(renderWithMutation("2:run-1"));
    });
    await flush();
    expect(localCalls).toBe(2);
    expect(prCalls).toBe(2);
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+25");

    // 2. writeWorkspaceFile success refreshes local git_status
    insertions = 42;
    const writePromise = writeWorkspaceFile({ threadId: "t1", cwd, relativePath: "README.md", contents: "updated" });
    const writeFrame = sent.find((f) => f.type === "workspace_write_file");
    expect(writeFrame).toBeDefined();
    if (writeFrame?.type === "workspace_write_file") {
      (frameCb as ((frame: HostFrame) => void) | null)?.({
        type: "command_result",
        reqId: writeFrame.reqId,
        ok: true,
        value: {
          workspaceFileWritten: {
            relativePath: "README.md",
            version: "v2",
            bytes: 7,
          },
        },
      } as unknown as HostFrame);
    }
    await act(async () => {
      await writePromise;
    });
    await flush();
    expect(localCalls).toBe(3);
    expect(prCalls).toBe(3);
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+42");

    // 3. debounced workspace_changed refreshes local git_status once for a burst
    insertions = 77;
    const wsSub = sent.find((f) => f.type === "subscribe_workspace");
    expect(wsSub).toBeDefined();
    if (wsSub?.type === "subscribe_workspace") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as unknown as HostFrame);
        (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as unknown as HostFrame);
        vi.advanceTimersByTime(WORKSPACE_MUTATION_DEBOUNCE_MS);
      });
    }
    await flush();
    expect(localCalls).toBe(4);
    expect(prCalls).toBe(4);
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+77");
  });

  it("shows loading during a slow cold-start git_status (>15s) and fills in automatically with no Retry or duplicate request", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {};
      },
      onState(cb) {
        stateCb = cb;
        return () => {};
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    const onStatusChange = vi.fn();
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              draftId="goat2-new-thread"
              activeThreadRef={{ threadId: "goat2-new-thread" }}
              gitCwd="/slow-repo"
              displayMode="panel"
              onStatusChange={onStatusChange}
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    for (const sub of sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
        });
      }
    }
    const firstReq = sent.find((frame) => frame.type === "git_status");
    expect(firstReq?.type).toBe("git_status");

    // While waiting past both the old 15s deadline and 30s: stays in loading state, zero alerts, zero Retry, zero duplicate host reads.
    expect(container.querySelector("[data-git-status-loading]")?.textContent).toContain("Loading Git status");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(45_000);
    });
    expect(container.querySelector("[data-git-status-loading]")?.textContent).toContain("Loading Git status");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.textContent).not.toContain("may still apply");
    expect(container.textContent).not.toContain("Retry");
    expect(sent.filter((frame) => frame.type === "git_status")).toHaveLength(1);

    // Late host answer resolves the original pending read and fills in automatically without Retry.
    await act(async () => {
      if (firstReq?.type === "git_status") {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: firstReq.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(12, 3) },
        } as unknown as HostFrame);
      }
    });
    await flush();

    expect(container.querySelector("[data-git-status-loading]")).toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+12");
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("-3");
    const statusFrames = sent.filter((frame) => frame.type === "git_status");
    expect(statusFrames.filter((frame) => frame.includePr === false)).toHaveLength(1);
    expect(statusFrames.filter((frame) => frame.includePr === true)).toHaveLength(1);
    expect(onStatusChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ status: expect.objectContaining({ isRepo: true }), error: null, pending: false }),
    );
    client.close();
  });

  it("retries quietly with backoff on retryable host errors and shows a read-specific message if retries exhaust", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {};
      },
      onState(cb) {
        stateCb = cb;
        return () => {};
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              draftId="goat2-new-thread"
              activeThreadRef={{ threadId: "goat2-new-thread" }}
              gitCwd="/timeout-repo"
              displayMode="panel"
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    for (const sub of sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
        });
      }
    }

    const failLatestWithHostTimeout = async () => {
      const req = sent.findLast((frame) => frame.type === "git_status");
      expect(req?.type).toBe("git_status");
      if (req?.type === "git_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({
            type: "command_result",
            reqId: req.reqId,
            ok: false,
            error: { code: "timeout", reason: "timeout", message: "git timed out", retryable: true },
          } as unknown as HostFrame);
        });
      }
      await flush();
    };

    // Walk through initial attempt + every quiet backoff retry while host replies with retryable timeout.
    for (const delay of GIT_STATUS_RETRY_DELAYS_MS) {
      await failLatestWithHostTimeout();
      expect(container.querySelector('[role="alert"]')).toBeNull();
      expect(container.querySelector("[data-git-status-loading]")).not.toBeNull();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(delay);
      });
    }
    // Final retry attempt fails -> surfaces read-specific timeout message (never "it may still apply") + Retry.
    await failLatestWithHostTimeout();
    expect(sent.filter((frame) => frame.type === "git_status")).toHaveLength(1 + GIT_STATUS_RETRY_DELAYS_MS.length);
    const alertText = container.querySelector('[role="alert"]')?.textContent ?? "";
    expect(alertText).toContain("Could not load Git status: timed out waiting for the host.");
    expect(alertText).not.toContain("may still apply");
    expect(container.textContent).toContain("Retry");

    // Manual Retry after exhaustion recovers cleanly when host succeeds.
    await act(async () => {
      [...container.querySelectorAll("button")].find((b) => b.textContent === "Retry")?.click();
    });
    const manualReq = sent.findLast((frame) => frame.type === "git_status");
    if (manualReq?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: manualReq.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(5, 1) },
        } as unknown as HostFrame);
      });
    }
    await flush();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+5");
    client.close();
  });

  it("renders local actions and Changes immediately while PR lookup is delayed 20s, showing inline spinner with zero vertical PR row shift", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {};
      },
      onState(cb) {
        stateCb = cb;
        return () => {};
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    const onStatusChange = vi.fn();
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              draftId="goat2-new-thread"
              activeThreadRef={{ threadId: "goat2-new-thread" }}
              gitCwd="/delayed-gh-repo"
              displayMode="panel"
              onStatusChange={onStatusChange}
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    for (const sub of sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
        });
      }
    }

    // Step 1: local git_status(includePr: false) is sent first and answers immediately.
    const localReq = sent.find((frame) => frame.type === "git_status");
    expect(localReq).toMatchObject({ type: "git_status", cwd: "/delayed-gh-repo", includePr: false });
    if (localReq?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: localReq.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(14, 3) },
        } as unknown as HostFrame);
      });
    }
    await flush();

    // Local actions and Changes counts render immediately; quiet inline PR spinner mounts inside Changes row with zero extra PR row.
    expect(container.querySelector("[data-git-status-loading]")).toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    const changesRow = container.querySelector("[data-changes-action]");
    expect(changesRow?.textContent).toContain("+14");
    expect(changesRow?.textContent).toContain("-3");
    expect(container.textContent).toContain("Commit, push & PR");
    expect(container.querySelector("[data-git-pr-row]")).toBeNull();
    const inlinePrSpinner = changesRow?.querySelector("[data-git-pr-loading]");
    expect(inlinePrSpinner).not.toBeNull();
    expect(inlinePrSpinner?.getAttribute("aria-label")).toContain("Loading pull request");
    expect(onStatusChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ status: expect.objectContaining({ refName: "goat2_live_parity" }), pending: false, error: null }),
    );

    // Step 2: separate PR lookup git_status(includePr: true) is held for 20s; local UI stays intact with zero extra PR row.
    const prReq = sent.find((frame) => frame.type === "git_status" && frame.includePr === true);
    expect(prReq).toMatchObject({ type: "git_status", cwd: "/delayed-gh-repo", includePr: true });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20_000);
    });
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+14");
    expect(container.querySelector("[data-git-pr-row]")).toBeNull();
    expect(container.querySelector("[data-changes-action] [data-git-pr-loading]")?.getAttribute("aria-label")).toContain(
      "Loading pull request",
    );
    expect(container.querySelector('[role="alert"]')).toBeNull();

    // Step 3: PR lookup resolves with an open PR; loading row clears and quick action updates.
    const pr = {
      host: "github.com",
      repository: "goat-si/goat",
      number: 7712,
      url: "https://github.com/goat-si/goat/pull/7712",
      state: "open" as const,
      title: "Local-first git status",
      headBranch: "goat2_live_parity",
      baseBranch: "goat2",
      isDraft: false,
      updatedAt: "2026-12-03T01:00:00Z",
      syncedAt: "2026-12-03T01:00:00Z",
    };
    if (prReq?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: prReq.reqId,
          ok: true,
          value: { gitStatus: { ...baseGitStatus(14, 3), pr } },
        } as unknown as HostFrame);
      });
    }
    await flush();
    expect(container.querySelector("[data-git-pr-loading]")).toBeNull();
    expect(container.querySelector("[data-git-pr-row]")?.textContent).toContain("#7712: Local-first git status");
    expect(container.textContent).toContain("Commit & push");
    expect(onStatusChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ status: expect.objectContaining({ pr: expect.objectContaining({ number: 7712 }) }) }),
    );
    client.close();
  });

  it("retries PR lookup quietly and keeps local section intact when PR lookup fails permanently", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {};
      },
      onState(cb) {
        stateCb = cb;
        return () => {};
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              draftId="goat2-new-thread"
              activeThreadRef={{ threadId: "goat2-new-thread" }}
              gitCwd="/failing-gh-repo"
              displayMode="panel"
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    for (const sub of sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
        });
      }
    }

    const localReq = sent.find((frame) => frame.type === "git_status" && frame.includePr === false);
    expect(localReq).toBeDefined();
    if (localReq?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: localReq.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(7, 1) },
        } as unknown as HostFrame);
      });
    }
    await flush();

    // Fail PR lookup across initial attempt + every quiet backoff retry with retryable rate_limited/timeout errors.
    for (const delay of GIT_STATUS_RETRY_DELAYS_MS) {
      const prReq = sent.findLast((frame) => frame.type === "git_status" && frame.includePr === true);
      expect(prReq?.type).toBe("git_status");
      if (prReq?.type === "git_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({
            type: "command_result",
            reqId: prReq.reqId,
            ok: false,
            error: { code: "rate_limited", reason: "rate_limited", message: "API rate limit exceeded", retryable: true },
          } as unknown as HostFrame);
        });
      }
      await flush();
      expect(container.querySelector('[role="alert"]')).toBeNull();
      expect(container.querySelector("[data-git-pr-row]")).toBeNull();
      expect(container.querySelector("[data-changes-action] [data-git-pr-loading]")).not.toBeNull();
      expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+7");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(delay);
      });
    }
    // Final PR retry fails -> PR loading clears, zero error alert, local section stays 100% intact.
    const finalPrReq = sent.findLast((frame) => frame.type === "git_status" && frame.includePr === true);
    if (finalPrReq?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: finalPrReq.reqId,
          ok: false,
          error: { code: "unavailable", reason: "gh_not_logged_in", message: "gh not logged in", retryable: false },
        } as unknown as HostFrame);
      });
    }
    await flush();

    expect(sent.filter((frame) => frame.type === "git_status" && frame.includePr === false)).toHaveLength(1);
    expect(sent.filter((frame) => frame.type === "git_status" && frame.includePr === true)).toHaveLength(
      1 + GIT_STATUS_RETRY_DELAYS_MS.length,
    );
    expect(container.querySelector("[data-git-pr-loading]")).toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("+7");
    expect(container.querySelector("[data-changes-action]")?.textContent).toContain("-1");
    client.close();
  });

  it("starts a fresh git_status flight and re-checks PR state after a workspace mutation", async () => {
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {
          frameCb = null;
        };
      },
      onState(cb) {
        stateCb = cb;
        return () => {
          stateCb = null;
        };
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              threadId="t-mut-fresh"
              gitCwd="/mut-burst-repo"
              displayMode="panel"
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    for (const sub of sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          (frameCb as ((frame: HostFrame) => void) | null)?.({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
        });
      }
    }

    // First local git_status is still in flight when a workspace mutation arrives.
    const firstLocal = sent.filter((f) => f.type === "git_status" && f.includePr === false);
    expect(firstLocal).toHaveLength(1);

    await act(async () => {
      notifyWorkspaceMutation("/mut-burst-repo");
    });
    const afterBurstLocal = sent.filter((f) => f.type === "git_status" && f.includePr === false);
    expect(afterBurstLocal).toHaveLength(2);

    // Resolve the second (fresh) local read -> PR lookup fires with threadId.
    const secondLocal = afterBurstLocal[1];
    if (secondLocal?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: secondLocal.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(2, 0) },
        } as unknown as HostFrame);
      });
    }
    await flush();
    const firstPr = sent.filter((f) => f.type === "git_status" && f.includePr === true);
    expect(firstPr).toHaveLength(1);
    if (firstPr[0]?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: (firstPr[0] as Extract<ClientFrame, { type: "git_status" }>).reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(2, 0) },
        } as unknown as HostFrame);
      });
    }
    await flush();

    // Another workspace mutation (e.g. external `gh pr create`) must re-check includePr: true.
    await act(async () => {
      notifyWorkspaceMutation("/mut-burst-repo");
    });
    const thirdLocal = sent.filter((f) => f.type === "git_status" && f.includePr === false).at(-1);
    if (thirdLocal?.type === "git_status") {
      await act(async () => {
        (frameCb as ((frame: HostFrame) => void) | null)?.({
          type: "command_result",
          reqId: thirdLocal.reqId,
          ok: true,
          value: { gitStatus: baseGitStatus(2, 0) },
        } as unknown as HostFrame);
      });
    }
    await flush();
    const secondPr = sent.filter((f) => f.type === "git_status" && f.includePr === true);
    expect(secondPr).toHaveLength(2);
    client.close();
  });
});
