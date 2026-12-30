// @vitest-environment jsdom
// Lane goat2_right_panel_git_pr S2: the details card of a thread on another machine reads its git, diff and PRs on the
// owner through the host (packages/contracts-rs/src/remoteThreadOps.ts OWNER).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi, beforeAll } from "vitest";
import GitActionsControl from "../components/GitActionsControl.tsx";
import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { installRemoteGitDom, remoteGitClient, type GitHandler } from "../forge/testing/forgePortTestHarness.ts";
import { demoWorld } from "../host/demoWorld";
import { HostProvider } from "../host/HostProvider";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../i18n";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(() => GitActionsControl.preload());

installRemoteGitDom();

const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
// The owner host projects the thread's linked PRs onto the card it serves, and the relayed card keeps them
// (crates/goat2-host-core/src/core/card_overlay.rs); the thread PR chip renders from the card (RL-C2, #4592).
const linkedPr = {
  host: "github.com", repository: "org/repo", number: 4242, url: "https://github.com/org/repo/pull/4242", state: "open" as const,
  title: "Remote linked PR", headBranch: "feat/remote", baseBranch: "main", isDraft: false, updatedAt: "2026-12-08T00:00:00Z",
};
const remoteCard: ThreadCard = { ...base, id: "remote-thread", machine, engine: { ...base.engine, cwd: "/repo" }, pullRequests: [linkedPr] };

afterEach(() => {
  useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
});

async function renderDetails(card: ThreadCard, handler: GitHandler, setup?: (client: HostClient) => void) {
  const { client, transport } = remoteGitClient(card, { forge: true, remotePanels: true }, handler);
  setup?.(client);
  const box = document.createElement("div");
  document.body.appendChild(box);
  const root = createRoot(box);
  useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef(card.id), "inline", true);
  await act(async () => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1StartedThreadDetailsProvider>
            <V1ThreadDetailsPopover threadId={card.id} card={card} cards={{ [card.id]: card }} />
            <V1StartedThreadCanvas threadId={card.id} card={card} cards={{ [card.id]: card }}>
              <div />
            </V1StartedThreadCanvas>
          </V1StartedThreadDetailsProvider>
        </HostProvider>
      </V1I18n>,
    );
    await new Promise((r) => setTimeout(r, 30));
  });
  const toggle = document.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
  if (toggle.getAttribute("aria-expanded") !== "true") act(() => toggle.click());
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  return { transport, cleanup: () => { act(() => root.unmount()); client.close(); box.remove(); } };
}

describe("Thread details card Version Control on another machine (lane goat2_right_panel_git_pr S2)", () => {
  const STATUS = {
    isRepo: true, refName: "feat/remote", isDefaultRef: false, hasUpstream: true, hasPrimaryRemote: true,
    aheadCount: 1, behindCount: 0, aheadOfDefaultCount: 1, hasWorkingTreeChanges: false,
    workingTree: { rootPath: "/repo", files: [], insertions: 0, deletions: 0 }, pr: null,
  };
  it("shows GOAT 1's Version Control, sends every git, diff and PR read to the owner machine, and shows card PRs without polling", async () => {
    const { transport, cleanup } = await renderDetails(remoteCard, (frame, emit) => {
      if (!("reqId" in frame)) return;
      if (frame.type === "git_status") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: STATUS } } as HostFrame));
      } else if (frame.type === "vcs_diff") {
        queueMicrotask(() => emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, machine, diff: {
          scope: "branch", state: "ready", baseRef: "origin/main", headRef: "feat/remote", from: "a", to: "b", turns: [],
          files: [{ path: "src/a.ts", previousPath: null, additions: 7, deletions: 1 }], totals: { count: 1, additions: 7, deletions: 1 } } } as HostFrame));
      } else if (frame.type === "thread_pull_request") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as HostFrame));
      } else if (frame.type === "pull_request_get") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequest: linkedPr } } as HostFrame));
      }
    });
    try {
      await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
      expect(document.body.textContent).not.toContain("isn't available yet");
      expect(document.body.querySelector("[data-changes-action]")?.textContent).toContain("Changes (vs origin/main)");
      expect(document.body.querySelector('[aria-label="Git action options"]')).not.toBeNull();
      expect(document.body.querySelector("[data-thread-details-branch]")?.textContent).toContain("feat/remote");
      // The linked PR comes from the owner's card: no thread_pull_request poll leaves this client.
      expect(document.body.textContent).toContain("#4242");
      expect(transport.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(0);
      // Opening the PR's checks reads it on demand, on the owner machine.
      const trigger = document.body.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
      expect(trigger).not.toBeNull();
      await act(async () => { trigger!.click(); await new Promise((r) => setTimeout(r, 30)); });
      for (const type of ["git_status", "vcs_diff", "pull_request_get"] as const) {
        const frames = transport.sent.filter((f) => f.type === type);
        expect(frames.length, type).toBeGreaterThan(0);
        for (const frame of frames) expect(frame, type).toMatchObject({ threadId: "remote-thread", machine });
      }
    } finally { cleanup(); }
  });

  it("initializes a non-repository workspace on the owner and refreshes status", async () => {
    let initialized = false;
    const { transport, cleanup } = await renderDetails(remoteCard, (frame, emit) => {
      if (!("reqId" in frame)) return;
      if (frame.type === "git_status") queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: { ...STATUS, isRepo: initialized } } } as HostFrame));
      if (frame.type === "git_init") { initialized = true; queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitInit: { cwd: frame.cwd } } } as HostFrame)); }
      if (frame.type === "thread_pull_request") queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as HostFrame));
    });
    try {
      const button = await vi.waitFor(() => { const b = [...document.querySelectorAll("button")].find((item) => item.textContent?.includes("Initialize Git")); expect(b).toBeDefined(); return b!; });
      await act(async () => { button.click(); });
      await vi.waitFor(() => expect(document.body.querySelector('[aria-label="Git action options"]')).not.toBeNull());
      expect(transport.sent.find((frame) => frame.type === "git_init")).toMatchObject({ cwd: remoteCard.effectiveCwd ?? remoteCard.engine.cwd, threadId: "remote-thread", machine });
      expect(transport.sent.filter((frame) => frame.type === "git_status").length).toBeGreaterThan(1);
    } finally { cleanup(); }
  });

  it("says the owner machine needs an update instead of reading locally", async () => {
    const message = "mac-studio needs an update to open this panel.";
    const { transport, cleanup } = await renderDetails(remoteCard, (frame, emit) => {
      if ("reqId" in frame && (frame.type === "git_status" || frame.type === "thread_pull_request")) {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: false,
          error: { code: "failed_precondition", reason: "remote_outdated", message, retryable: false } } as HostFrame));
      }
    });
    try {
      await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
      expect(document.body.textContent).toContain(message);
      expect(transport.sent.filter((f) => f.type === "git_status").every((f) => (f as { machine?: unknown }).machine !== undefined)).toBe(true);
    } finally { cleanup(); }
  });
});

describe("Commit on another machine (lane goat2_right_panel_git_pr S4)", () => {
  it("writes the commit on the owner machine and offers no local editor for its files", async () => {
    const status = {
      isRepo: true, refName: "feat/remote", isDefaultRef: false, hasUpstream: true, hasPrimaryRemote: true,
      aheadCount: 0, behindCount: 0, aheadOfDefaultCount: 0, hasWorkingTreeChanges: true,
      workingTree: { rootPath: "/repo", files: [{ path: "src/a.ts", insertions: 3, deletions: 1 }], insertions: 3, deletions: 1 }, pr: null,
    };
    const { transport, cleanup } = await renderDetails(remoteCard, (frame, emit) => {
      if (!("reqId" in frame)) return;
      if (frame.type === "git_status") queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: status } } as HostFrame));
      else if (frame.type === "thread_pull_request") queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as HostFrame));
      else if (frame.type === "git_run_action") queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitAction: {
        action: "commit", branch: { status: "skipped_not_requested" }, commit: { status: "created", commitSha: "abc", subject: "Fix" },
        push: { status: "skipped_not_requested" }, pr: { status: "skipped_not_requested" } } } } as HostFrame));
    });
    try {
      await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
      // The contextual quick action for a dirty branch without a remote PR flow opens the commit dialog.
      const options = document.querySelector<HTMLButtonElement>('[aria-label="Git action options"]')!;
      await act(async () => { options.click(); await new Promise((r) => setTimeout(r, 30)); });
      const commitItem = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.includes("Commit"))!;
      await act(async () => { commitItem.click(); await new Promise((r) => setTimeout(r, 30)); });
      const open = document.querySelector<HTMLButtonElement>('button[aria-label="Open src/a.ts in editor"]');
      expect(open).not.toBeNull();
      expect(open!.disabled).toBe(true);
      const message = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Commit message"]');
      if (message) await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
        setter.call(message, "Fix");
        message.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const submit = [...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Commit")!;
      await act(async () => { submit.click(); await new Promise((r) => setTimeout(r, 30)); });
      const writes = transport.sent.filter((f) => f.type === "git_run_action");
      expect(writes).toHaveLength(1);
      expect(writes[0]).toMatchObject({ threadId: "remote-thread", machine, action: "commit" });
    } finally {
      cleanup();
    }
  });
});

describe("Thread details of a lane on another machine (lane goat2_remote_workspace_identity)", () => {
  // As thread.read shows the fleet's lanes: a GOAT-managed worktree of goat2 on cc-13, no projectId on this host.
  const lane: ThreadCard = {
    ...base, id: "remote-lane", projectId: null, machine: { nodeId: "node-cc13", name: "cc-13" },
    engine: { ...base.engine, cwd: "/home/ubuntu/Developer/goat2" },
    effectiveCwd: "/home/ubuntu/.goat2/worktrees/goat2/goat2_perf_invariants-1f604bf5e95a4c1e",
    workspace: { mode: "worktree", root: "/home/ubuntu/Developer/goat2", worktreePath: "/home/ubuntu/.goat2/worktrees/goat2/goat2_perf_invariants-1f604bf5e95a4c1e",
      branch: "goat2_perf_invariants", baseRef: "goat2", managed: true, preparation: "ready" },
  };

  it("shows the worktree on its machine and the branch, as a local thread shows them, never the raw folder", async () => {
    // The owner's Git status read is still on its way: the card already names the workspace and the branch.
    const { cleanup } = await renderDetails(lane, () => {});
    try {
      await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
      const runContext = document.querySelector("[data-thread-panel-run-context] [data-composer-context-control]");
      expect(runContext?.getAttribute("aria-label")).toBe("Run context: cc-13, Worktree · cc-13");
      expect(runContext?.textContent).toContain("Worktree · cc-13");
      expect(document.querySelector("[data-thread-details-branch]")?.textContent).toBe("goat2_perf_invariants");
      expect(document.body.textContent).not.toContain("Remote workspace on");
      expect(document.body.textContent).not.toContain(lane.workspace!.worktreePath!);
    } finally { cleanup(); }
  });

  it("ends a Git status read the owner never answers with an error and Retry, which reads again", async () => {
    const { transport, cleanup } = await renderDetails(lane, (frame, emit) => {
      if ("reqId" in frame && frame.type === "thread_pull_request") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as HostFrame));
      }
      // git_status: no answer, ever (a peer panel request stuck on the owner).
    }, (client) => { (client as unknown as { remoteGitStatusTimeoutMs: number }).remoteGitStatusTimeoutMs = 300; });
    try {
      expect(document.querySelector("[data-git-status-loading]")).not.toBeNull();
      const alert = await vi.waitFor(() => {
        const found = [...document.querySelectorAll('[role="alert"]')].find((el) => el.textContent?.includes("cc-13 did not answer"));
        expect(found).toBeDefined();
        return found!;
      }, { timeout: 3000, interval: 50 });
      expect(document.querySelector("[data-git-status-loading]")).toBeNull();
      const sent = transport.sent.filter((f) => f.type === "git_status").length;
      const retry = [...alert.querySelectorAll("button")].find((b) => b.textContent === "Retry")!;
      await act(async () => { retry.click(); await new Promise((r) => setTimeout(r, 30)); });
      expect(transport.sent.filter((f) => f.type === "git_status").length).toBe(sent + 1);
      expect(document.querySelector("[data-git-status-loading]")).not.toBeNull();
    } finally { cleanup(); }
  });
});

