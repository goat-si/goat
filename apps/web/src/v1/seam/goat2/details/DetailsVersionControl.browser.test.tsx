import "../../../../app.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { scopedThreadKey } from "@goat2/client-runtime/environment";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost } from "../../../../host/fakeHost";
import type { DiffList } from "../../../../host/wire";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { selectThreadDiffPanelSelection, useDiffPanelStore } from "../../../diffPanelStore";
import { useChangesScopeStore } from "../../state/review";
import { installForgePort } from "../forge/forgePort";
import { createTestForgePort, PR_OPEN } from "../forge/forgeUi.fixtures";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { useRightPanelStore } from "../../../rightPanelStore";

// GOAT 1 details card (v1 chat/ThreadDetailsPanel.tsx:216-247, GitActionsControl.tsx:943-1104, ChangesAction.tsx):
// a branch whose work is committed reads "Changes (vs <base>) +x -y" from the branch comparison, the git actions are
// one split quick-action button with a chevron menu, and opening Changes shows the branch comparison.
const BRANCH: DiffList = {
  scope: "branch", state: "ready", baseRef: "origin/main", headRef: "feat/x", from: "aaa", to: "bbb", turns: [],
  files: [
    { path: "src/billing.ts", previousPath: null, additions: 10, deletions: 3 },
    { path: "src/billing.test.ts", previousPath: null, additions: 2, deletions: 0 },
  ],
  totals: { count: 2, additions: 12, deletions: 3 },
} as DiffList;

async function renderCard(options: { readonly behind?: number; readonly ahead?: number; readonly branch?: DiffList | Error; readonly dirty?: boolean; readonly legacyWorktree?: boolean; readonly rootPath?: string }) {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, getGitStatus: async (input) => {
    const status = await base.getGitStatus(input);
    const clean = { hasWorkingTreeChanges: false, workingTree: { ...status.workingTree, files: [], insertions: 0, deletions: 0 } };
    return { ...status, refName: "feat/x", aheadCount: options.ahead ?? 2, behindCount: options.behind ?? 0, aheadOfDefaultCount: 2,
      ...(options.dirty ? {} : clean),
      ...(options.rootPath ? { workingTree: { ...(options.dirty ? status.workingTree : clean.workingTree), rootPath: options.rootPath } } : {}) };
  } });
  const world = demoWorld();
  if (options.legacyWorktree) {
    // A worktree card from an older host without effectiveCwd: Git writes fail closed (host/threadCwd.ts).
    const thread = world.threads["t-billing"]!;
    thread.card = { ...thread.card, pullRequests: [PR_OPEN], effectiveCwd: undefined, workspace: { mode: "worktree", root: "/repo", worktreePath: "/wt/billing", branch: "feat/x", baseRef: "main", managed: true, preparation: null } } as typeof thread.card;
  }
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const reads: string[] = [];
  let settled: Promise<unknown> = Promise.resolve();
  client.vcsDiff = async (input) => {
    reads.push(input.scope);
    const answer = options.branch instanceof Error ? Promise.reject(options.branch) : Promise.resolve(options.branch ?? BRANCH);
    settled = answer.catch(() => {});
    return answer;
  };
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef("t-billing"), "inline", false);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} toggleSidebar={() => {}} /></HostProvider>);
  await vi.waitFor(() => expect(host.querySelector('[data-header-slot]')?.textContent).toContain("Refactor billing webhooks"));
  const toggle = host.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
  if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
  await vi.waitFor(() => expect(document.querySelector('[aria-label="Version Control"]' + (options.legacyWorktree ? "" : " [data-changes-action]"))).not.toBeNull());
  const section = document.querySelector<HTMLElement>('[aria-label="Version Control"]')!;
  return { section, reads, settled: () => settled, cleanup: () => { root.unmount(); client.close(); host.remove(); installForgePort(null); } };
}

it("shows GOAT 1's Changes row against the branch base and the split git action control", async () => {
  const { section, reads, cleanup } = await renderCard({});
  try {
    await vi.waitFor(() => expect(section.querySelector('[data-changes-action]')?.textContent).toContain("Changes (vs origin/main)"));
    const changes = section.querySelector<HTMLElement>('[data-changes-action]')!;
    expect(changes.textContent).toContain("+12");
    expect(changes.textContent).toContain("-3");
    expect(reads).toContain("branch");
    // v1 has no "Branch:" / "N ahead · N behind" text rows and no permanent Pull row.
    expect(section.textContent).not.toContain("Branch:");
    expect(section.textContent).not.toMatch(/ahead · /);
    expect(section.querySelector('button[aria-label^="Pull"]')).toBeNull();
    // Split control: the contextual quick action plus the chevron menu.
    expect(section.querySelector('[aria-label="Git action options"]')).not.toBeNull();
  } finally { cleanup(); }
});

it("opening Changes from the card shows the branch comparison even after the Thread scope was chosen", async () => {
  const ref = rightPanelThreadRef("t-billing");
  useDiffPanelStore.getState().selectGitScope(ref, "uncommitted");
  useChangesScopeStore.getState().setThreadScope(scopedThreadKey(ref), true);
  const { section, cleanup } = await renderCard({});
  try {
    await userEvent.click(section.querySelector<HTMLButtonElement>('[data-changes-action]')!);
    await vi.waitFor(() => expect(document.querySelector('[data-right-panel="diff"]')).not.toBeNull());
    expect(selectThreadDiffPanelSelection(useDiffPanelStore.getState().byThreadKey, ref).kind).toBe("branch");
    expect(useChangesScopeStore.getState().threadScope[scopedThreadKey(ref)]).toBeUndefined();
  } finally { useRightPanelStore.getState().close(ref); cleanup(); }
});

it("falls back to the working tree when the branch comparison cannot be read", async () => {
  const { section, reads, settled, cleanup } = await renderCard({ branch: new Error("git failed"), dirty: true });
  try {
    await vi.waitFor(() => expect(reads).toContain("branch"));
    await settled();
    await vi.waitFor(() => expect(section.querySelector('[data-changes-action]')?.textContent).toContain("Changes (Uncommitted)"));
    expect(section.querySelector('[data-changes-action]')?.textContent).toContain("+100");
  } finally { cleanup(); }
});

it("shows a linked PR even when the thread's folder cannot be used", async () => {
  const { section, cleanup } = await renderCard({ legacyWorktree: true });
  try {
    await vi.waitFor(() => expect(section.querySelector("[data-thread-pr-chip]")).not.toBeNull());
    expect(section.querySelector("[data-git-actions-control]")).toBeNull();
  } finally { cleanup(); }
});

it("warns that a clean branch is behind in the git action menu, as GOAT 1 does", async () => {
  const { section, cleanup } = await renderCard({ behind: 1, ahead: 0 });
  try {
    await userEvent.click(section.querySelector<HTMLButtonElement>('[aria-label="Git action options"]')!);
    await vi.waitFor(() => expect(document.body.textContent).toContain("Behind upstream. Pull/rebase first."));
  } finally { await userEvent.keyboard("{Escape}"); cleanup(); }
});

it("opens a changed file of the commit dialog in the editor at the repository root, as GOAT 1 does", async () => {
  const openInEditor = vi.fn(async () => {});
  (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", openInEditor,
    getAvailableEditors: async () => ({ editors: ["cursor"], revealKind: "finder" }) };
  // The thread works in a subfolder of a worktree; git reports paths against the worktree root.
  const { section, cleanup } = await renderCard({ dirty: true, rootPath: "/wt/billing" });
  try {
    await userEvent.click(section.querySelector<HTMLButtonElement>('[aria-label="Git action options"]')!);
    await vi.waitFor(() => expect(document.querySelector('[role="menu"]')?.textContent).toContain("Commit"));
    const commit = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.includes("Commit"))!;
    await userEvent.click(commit);
    const open = await vi.waitFor(() => {
      const button = document.querySelector<HTMLButtonElement>('button[aria-label="Open apps/web/src/App.tsx in editor"]');
      expect(button).not.toBeNull();
      return button!;
    });
    expect(open.disabled).toBe(false);
    await userEvent.click(open);
    await vi.waitFor(() => expect(openInEditor).toHaveBeenCalled());
    expect(openInEditor.mock.calls[0]![0]).toMatchObject({ path: "/wt/billing/apps/web/src/App.tsx", editor: "cursor" });
  } finally { await userEvent.keyboard("{Escape}"); cleanup(); delete (window as { goat2Desktop?: unknown }).goat2Desktop; }
});
