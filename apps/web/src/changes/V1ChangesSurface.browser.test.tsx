// P3-D Changes tab in Chromium: the lifted v1 DiffPanel over the host's vcs_diff / vcs_patch frames. The list comes
// first and carries no patch; each file's patch is its own vcs_patch read for that file (PRD part3/diff.md section 5);
// the scope menu holds This turn, Thread and Uncommitted (section 3).
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { RunId, ThreadId } from "@goat2/contracts";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, DiffList, HostFrame, ThreadCard } from "../host/wire.ts";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { useDiffPanelStore } from "../diffPanelStore";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { useChangesScopeStore } from "../state/review";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useChangesFilterStore } from "./changesFilterStore";
import { V1ChangesSurface } from "./V1ChangesSurface";

// Load-tolerant waits (a full parallel suite on a loaded Mac took over 5 s for the lazy panel chunk; lane C report):
// every poll may wait 30 s and a test 90 s, so a slow machine only waits longer.
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const FROM = "1".repeat(40);
const TO = "2".repeat(40);
const FILES = [
  { path: "src/a.ts", previousPath: null, changeType: "change", additions: 2, deletions: 1 },
  { path: "src/new.ts", previousPath: null, changeType: "new", additions: 1, deletions: 0 },
  { path: "old.md", previousPath: null, changeType: "deleted", additions: 0, deletions: 1 },
];

function patchFor(path: string) {
  if (path === "src/new.ts") return "diff --git a/src/new.ts b/src/new.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/new.ts\n@@ -0,0 +1 @@\n+export const fresh = 1;\n";
  if (path === "old.md") return "diff --git a/old.md b/old.md\ndeleted file mode 100644\n--- a/old.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n";
  return "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,3 @@\n-const a = 1;\n+const a = 2;\n+const b = 3;\n const c = 4;\n";
}

class VcsHost implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  /** The commit range the next list names (a later run or new edits move it). */
  range = { from: FROM, to: TO };
  cards: ThreadCard[] = [];
  /** The branches a comparison names. */
  refs = { baseRef: "origin/main", headRef: "feature" };
  /** Holds the answers to vcs_diff until releaseDiff, as a slow host does. */
  holdDiff = false;
  private heldDiffs: HostFrame[] = [];
  releaseDiff() {
    this.holdDiff = false;
    for (const frame of this.heldDiffs.splice(0)) this.emit(frame);
  }
  patchOverride: ((path: string) => string | undefined) | null = null;
  fileContentsOverride: ((frame: { oldPath: string; newPath: string; changeType: string }) => { oldContents: string; newContents: string } | undefined) | null = null;
  /** host_status advertises the pull request refresh feed (threadPrTracking). */
  prTracking = false;
  /** The pr scope answers unavailable with this message (the host's sentence). */
  prUnavailable: string | null = null;
  private frames = new Set<(frame: HostFrame) => void>();
  /** Sends a pull_request_refreshes epoch on the client's feed subscription. */
  emitRefresh(epoch: number) {
    const sub = this.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_pull_request_refreshes" }> => f.type === "subscribe_pull_request_refreshes");
    if (!sub) throw new Error("no subscribe_pull_request_refreshes sent");
    this.emit({ type: "pull_request_refreshes", subId: sub.subId, epoch } as HostFrame);
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
    queueMicrotask(() => {
      if (frame.type === "subscribe_host_status") {
        if (this.prTracking) this.emit({ type: "host_status", subId: frame.subId, threadPrTracking: true } as HostFrame);
      } else if (frame.type === "subscribe_cards") {
        this.emit({
          type: "cards_snapshot",
          subId: frame.subId,
          cursor: this.cards.length,
          cards: this.cards,
        } as unknown as HostFrame);
      } else if (frame.type === "vcs_diff") {
        if (frame.scope === "pr" && this.prUnavailable !== null) {
          this.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId,
            diff: { scope: "pr", state: "unavailable", message: this.prUnavailable, files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] } as DiffList });
          return;
        }
        const branch = frame.scope === "branch" || frame.scope === "pr";
        const to = frame.scope === "staged" ? "4".repeat(40) : frame.scope === "unstaged" ? "5".repeat(40) : this.range.to;
        const diff: DiffList = {
          scope: frame.scope, state: "ready", runId: "run-1", turn: 1, from: this.range.from, to, files: FILES,
          ...(branch ? { baseRef: frame.baseRef ?? this.refs.baseRef, headRef: this.refs.headRef } : {}),
          totals: { count: 3, additions: 3, deletions: 2 },
          turns: [{ turn: 0, runId: null, status: "ready", capturedAt: "2026-11-29T00:00:00Z" },
            { turn: 1, runId: "run-1", status: "ready", capturedAt: "2026-11-29T00:01:00Z" }],
        };
        const answer: HostFrame = { type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff };
        if (this.holdDiff) this.heldDiffs.push(answer);
        else this.emit(answer);
      } else if (frame.type === "list_refs") {
        const ref = (name: string, remote?: string) => ({
          name, current: name === "feature", isDefault: name === "main", worktreePath: null,
          ...(remote ? { isRemote: true, remoteName: remote } : {}),
        });
        const refs = frame.refKind === "remote" ? [ref("origin/main", "origin"), ref("origin/release", "origin")] : [ref("feature"), ref("main"), ref("release")];
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true,
          value: { listRefs: { refs, isRepo: true, hasPrimaryRemote: true, nextCursor: null, totalCount: refs.length } } } as HostFrame);
      } else if (frame.type === "vcs_patch") {
        this.emit({ type: "vcs_patch", reqId: frame.reqId, threadId: frame.threadId,
          patch: { patch: frame.paths.map((p) => this.patchOverride?.(p) ?? patchFor(p)).join(""), truncated: false } });
      } else if (frame.type === "vcs_diff_file_contents") {
        const contents = this.fileContentsOverride?.(frame);
        if (contents) {
          this.emit({ type: "vcs_diff_file_contents", reqId: frame.reqId, threadId: frame.threadId, contents });
        }
      }
    });
  }
  private emit(frame: HostFrame) { for (const cb of this.frames) cb(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  private states = new Set<(state: ConnectionState) => void>();
  onState(cb: (state: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  setState(state: ConnectionState) { this.state = state; for (const cb of this.states) cb(state); }
  close() {}
}

function makeCard(threadId: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: threadId,
    kind: overrides.kind ?? "user",
    title: "Test thread",
    projectId: null,
    botId: null,
    parent: overrides.parent ?? null,
    engine: { provider: "codex", model: "gpt-5" },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:00Z",
    epoch: 1,
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as unknown as ThreadCard;
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useDiffPanelStore.setState({ byThreadKey: {}, branchBaseRefByThreadKey: {} });
  useChangesScopeStore.setState({ threadScope: {} });
  useChangesFilterStore.setState({ byThreadId: {} });
  useRightPanelStore.setState({ byThreadKey: {} });
  localStorage.clear();
});

function mount(
  threadId = "t-changes",
  connection: ConnectionState = "open",
  cardOverrides?: Partial<ThreadCard>,
  configureHost?: (host: VcsHost) => void,
  panel?: { readonly cards: readonly ThreadCard[]; readonly render: (row: HTMLElement) => ReactNode },
) {
  const host = new VcsHost();
  host.state = connection;
  configureHost?.(host);
  const card = makeCard(threadId, cardOverrides);
  host.cards = [card, ...(panel?.cards ?? [])];
  const client = new HostClient(host, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards: Object.fromEntries(host.cards.map((entry) => [entry.id, entry])), bots: {}, lines: {} }), save: () => {} },
    demo: null,
  });
  const row = document.createElement("div");
  row.style.cssText = "display:flex;flex-direction:column;width:900px;height:700px";
  // Before the v1 portal root, as the app root is (an earlier test may have created the portal root).
  document.body.prepend(row);
  const root = createRoot(row);
  cleanups.push(() => { root.unmount(); row.remove(); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1Boundary style={{ display: "flex", flexDirection: "column", flex: "1 1 0%", minHeight: 0 }}>
        {panel ? panel.render(row) : <V1ChangesSurface threadId={threadId} cwd="/work/repo" visible />}
      </V1Boundary>
    </HostProvider>,
  );
  return { host, row };
}

const diffs = (host: VcsHost) => host.sent.filter((f): f is Extract<ClientFrame, { type: "vcs_diff" }> => f.type === "vcs_diff");
const patches = (host: VcsHost) => host.sent.filter((f): f is Extract<ClientFrame, { type: "vcs_patch" }> => f.type === "vcs_patch");

it("defaults human coding threads to Branch vs base and reads each file's patch on its own", async () => {
  const { host, row } = mount("t-changes-human", "open", { kind: "user", parent: null });
  // The panel is a lazy import: its first read waits for the chunk (review r2 P2).
  await expect.poll(() => diffs(host).length).toBeGreaterThan(0);
  expect(diffs(host)[0]).toMatchObject({ scope: "branch", threadId: "t-changes-human", ignoreWhitespace: true });
  await expect.poll(() => row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("Branch vs base");
  await expect.poll(() => row.querySelector('[aria-label="Comparing feature against origin/main"]') !== null).toBe(true);
  // Every patch read names one file of the listed range.
  await expect.poll(() => patches(host).length).toBe(3);
  for (const frame of patches(host)) {
    expect(frame).toMatchObject({ threadId: "t-changes-human", from: FROM, to: TO });
    expect(frame.paths).toHaveLength(1);
  }
  expect(new Set(patches(host).map((f) => f.paths[0]))).toEqual(new Set(FILES.map((f) => f.path)));
  // File headers live in the diff view's shadow root.
  const shown = () => [...row.querySelectorAll("diffs-container")].map((c) => c.shadowRoot?.textContent ?? "").join(" ");
  await expect.poll(shown).toContain("src/new.ts");
  expect(shown()).toContain("old.md");
  // Three files: the file tree starts open (PRD diff.md decision 8), on the panel's right edge.
  await expect.poll(() => row.querySelector('aside[aria-label]:not([hidden])') !== null || row.querySelector("aside:not([hidden])") !== null).toBe(true);
  expect(row.querySelector('[aria-label="Hide file tree"]')).not.toBeNull();
  // 178px with a 0.5px line on its left (PRD part3/diff.md tree width).
  const tree = row.querySelector<HTMLElement>('aside:not([hidden])');
  expect(tree).not.toBeNull();
  await expect.poll(() => Math.round(tree!.getBoundingClientRect().width)).toBe(178);
  // Chromium draws a 0.5px border as one device pixel at a device pixel ratio of 1, so the class is what is checked.
  expect(tree!.className).toContain("border-l-[0.5px]");
});

it("defaults worker/bot threads to This turn, and keeps sticky user scope on human threads", async () => {
  const worker = mount("t-changes-worker", "open", { kind: "worker", parent: null });
  await expect.poll(() => diffs(worker.host).length).toBeGreaterThan(0);
  expect(diffs(worker.host)[0]).toMatchObject({ scope: "turn", threadId: "t-changes-worker", ignoreWhitespace: true });
  expect(diffs(worker.host)[0]!.runId).toBeUndefined();
  await expect.poll(() => worker.row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("This turn");

  // Switching a human coding thread to "This turn" sticks in useDiffPanelStore instead of reverting to Branch vs base.
  const human = mount("t-changes-sticky", "open", { kind: "user", parent: null });
  const trigger = await expect.poll(() => human.row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => human.row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await expect.poll(() => trigger.textContent).toBe("Branch vs base");
  await userEvent.click(trigger);
  const thisTurn = await expect.poll(() => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === "This turn"))
    .toBeDefined().then(() => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === "This turn")!);
  await userEvent.click(thisTurn);
  await expect.poll(() => diffs(human.host).some((f) => f.scope === "turn")).toBe(true);
  await expect.poll(() => human.row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("This turn");
});

it("keeps the finder on one row at 520px and exposes status filters by keyboard", async () => {
  const { row } = mount("t-narrow-filter", "open", { kind: "user", parent: null });
  row.style.width = "520px";
  const toggle = () => row.querySelector<HTMLButtonElement>("[data-changes-filter-menu]");
  await expect.poll(() => toggle()?.checkVisibility()).toBe(true);
  expect(row.querySelector<HTMLElement>("[data-changes-frontier-filters]")!.offsetHeight).toBeLessThanOrEqual(40);
  toggle()!.focus();
  await userEvent.keyboard("{Enter}");
  const option = () => document.querySelector<HTMLButtonElement>('[data-slot="popover-popup"] [data-status-filter="added"]');
  await expect.poll(() => option()?.checkVisibility()).toBe(true);
  await userEvent.click(option()!);
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => toggle()?.textContent).toContain("Added");
  await expect.poll(() => document.activeElement === toggle()).toBe(true);
});

it("ChangesFilterToolbar actually filters rendered DiffPanel files, shows cyan modified badge, and handles empty filter state", async () => {
  const { host, row } = mount("t-changes-filter-live", "open", { kind: "user", parent: null });
  await expect.poll(() => patches(host).length).toBe(3);
  const shown = () => [...row.querySelectorAll("diffs-container")].map((c) => c.shadowRoot?.textContent ?? "").join(" ");
  await expect.poll(shown).toContain("src/a.ts");
  await expect.poll(shown).toContain("src/new.ts");
  await expect.poll(shown).toContain("old.md");

  // Filter to Added -> DiffPanel only renders src/new.ts (hides src/a.ts and old.md)
  const addedBtn = await expect.poll(() => row.querySelector<HTMLButtonElement>('[data-status-filter="added"]'))
    .not.toBeNull().then(() => row.querySelector<HTMLButtonElement>('[data-status-filter="added"]')!);
  await userEvent.click(addedBtn);
  await expect.poll(shown).toContain("src/new.ts");
  await expect.poll(() => shown().includes("src/a.ts")).toBe(false);
  expect(shown()).not.toContain("old.md");

  // Filter to Modified -> modified badge M renders cyan #1ca1c7 (rgb(28, 161, 199))
  const modifiedBtn = row.querySelector<HTMLButtonElement>('[data-status-filter="modified"]')!;
  await userEvent.click(modifiedBtn);
  await expect.poll(shown).toContain("src/a.ts");
  await expect.poll(() => shown().includes("src/new.ts")).toBe(false);
  const modBadge = row.querySelector<HTMLElement>('[data-changes-file-jump="src/a.ts"] span');
  expect(modBadge?.textContent).toBe("M");
  expect(getComputedStyle(modBadge!).color).toBe("rgb(28, 161, 199)");

  // Unmatched search query shows DiffPanel empty-filter state and Reset filter restores all diffs
  const searchInput = row.querySelector<HTMLInputElement>('input[aria-label="Find changed files"]')!;
  await userEvent.fill(searchInput, "no-such-file.xyz");
  await expect.poll(() => row.querySelector("[data-diff-panel-filter-empty]") !== null).toBe(true);
  const resetBtn = row.querySelector<HTMLButtonElement>("[data-diff-panel-filter-empty] button")!;
  await userEvent.click(resetBtn);
  await expect.poll(() => row.querySelector("[data-diff-panel-filter-empty]")).toBeNull();
  await expect.poll(shown).toContain("src/a.ts");
  await expect.poll(shown).toContain("src/new.ts");
  await expect.poll(shown).toContain("old.md");
});

it("offers This turn, Thread and Uncommitted, and Thread reads the thread scope", async () => {
  const { host, row } = mount();
  const trigger = await expect.poll(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await userEvent.click(trigger);
  const items = await expect.poll(() => [...document.querySelectorAll('[role="menuitemradio"]')].map((n) => n.textContent?.trim()))
    .toEqual(expect.arrayContaining(["This turn", "Thread", "Uncommitted", "Staged", "Unstaged", "Branch vs base"]))
    .then(() => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')]);
  expect(items.map((n) => n.textContent?.trim()).slice(0, 6)).toEqual(["This turn", "Thread", "Uncommitted", "Staged", "Unstaged", "Branch vs base"]);
  await userEvent.click(items.find((n) => n.textContent?.trim() === "Thread")!);
  await expect.poll(() => diffs(host).some((f) => f.scope === "thread")).toBe(true);
  await expect.poll(() => row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("Thread");
  for (const [label, scope] of [["Staged", "staged"], ["Unstaged", "unstaged"]] as const) {
    await userEvent.click(trigger);
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === label);
    expect(item).toBeDefined();
    await userEvent.click(item!);
    await expect.poll(() => diffs(host).some((f) => f.scope === scope)).toBe(true);
    await expect.poll(() => trigger.textContent).toBe(label);
    await expect.poll(() => patches(host).some((f) => f.to === (scope === "staged" ? "4".repeat(40) : "5".repeat(40)))).toBe(true);
  }
  expect(localStorage.getItem("goat:diff-panel-state:v1")).toContain("unstaged");
  const other = mount("t-changes-other");
  const otherTrigger = await expect.poll(() => other.row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => other.row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await userEvent.click(otherTrigger);
  await userEvent.click([...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === "Staged")!);
  await expect.poll(() => otherTrigger.textContent).toBe("Staged");
  const remount = mount();
  await expect.poll(() => remount.row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("Unstaged");
});

it("reads loaded patches again when a refreshed list names another commit range", async () => {
  // Its own thread: the lists and patches read by the tests above stay cached for theirs.
  const { host, row } = mount("t-changes-refresh");
  await expect.poll(() => patches(host).length).toBe(3);
  const NEXT = "3".repeat(40);
  host.range = { from: TO, to: NEXT };
  const refresh = row.querySelector<HTMLElement>('[aria-label="Refresh diff"]');
  expect(refresh).not.toBeNull();
  await userEvent.click(refresh!);
  await expect.poll(() => diffs(host).length).toBeGreaterThan(1);
  // Every file's patch is read again for the new range (v1's refresh on a new preview revision).
  await expect.poll(() => new Set(patches(host).filter((f) => f.to === NEXT).map((f) => f.paths[0])))
    .toEqual(new Set(FILES.map((f) => f.path)));
  for (const frame of patches(host).filter((f) => f.to === NEXT)) expect(frame.from).toBe(TO);
});

it("reads the list once the connection opens, without a click", async () => {
  // A Changes tab restored on a cold start, before the host connection is up.
  const { host, row } = mount("t-changes-reconnect", "closed");
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(diffs(host)).toHaveLength(0);
  host.setState("open");
  await expect.poll(() => diffs(host).length).toBeGreaterThan(0);
  await expect.poll(() => patches(host).length).toBe(3);
  expect(row.textContent).not.toContain("Not connected to the host.");
});

it("Branch vs base reads the branch scope, names its base, and reads again with a picked base", async () => {
  const { host, row } = mount("t-changes-branch");
  const trigger = await expect.poll(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await userEvent.click(trigger);
  const item = await expect.poll(() => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === "Branch vs base"))
    .toBeDefined().then(() => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim() === "Branch vs base")!);
  await userEvent.click(item);
  await expect.poll(() => diffs(host).some((f) => f.scope === "branch" && f.baseRef === undefined)).toBe(true);
  await expect.poll(() => row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("Branch vs base");
  // The header names the comparison as v1 does: the branch against its base.
  await expect.poll(() => row.querySelector('[aria-label="Comparing feature against origin/main"]') !== null).toBe(true);
  // The base picker lists the folder's branches (list_refs) and a pick reads the list again with that base.
  const picker = row.querySelector<HTMLElement>('[aria-label^="Change comparison target."]');
  expect(picker).not.toBeNull();
  await userEvent.click(picker!);
  const release = await expect.poll(() => [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((n) => n.textContent?.includes("release")))
    .toBeDefined().then(() => [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((n) => n.textContent?.includes("release"))!);
  await userEvent.click(release);
  await expect.poll(() => diffs(host).some((f) => f.scope === "branch" && typeof f.baseRef === "string" && f.baseRef.includes("release"))).toBe(true);
  expect(host.sent.some((f) => f.type === "list_refs")).toBe(true);
});

it("expands unchanged context lines in DiffPanel via vcs_diff_file_contents", async () => {
  const originalLines = Array.from({ length: 40 }, (_, i) => `context-line-${i + 1}`);
  const changedLines = originalLines.map((line, i) => (i === 29 ? "context-line-30-changed" : line));
  const partialPatch = [
    "diff --git a/src/a.ts b/src/a.ts",
    "index 1111111..2222222 100644",
    "--- a/src/a.ts",
    "+++ b/src/a.ts",
    "@@ -27,7 +27,7 @@",
    " context-line-27",
    " context-line-28",
    " context-line-29",
    "-context-line-30",
    "+context-line-30-changed",
    " context-line-31",
    " context-line-32",
    " context-line-33",
    "",
  ].join("\n");

  const { host, row } = mount("t-changes-expand-context", "open", { kind: "user", parent: null }, (h) => {
    h.patchOverride = (p) => (p === "src/a.ts" ? partialPatch : undefined);
    h.fileContentsOverride = (f) =>
      f.newPath === "src/a.ts"
        ? { oldContents: `${originalLines.join("\n")}\n`, newContents: `${changedLines.join("\n")}\n` }
        : undefined;
  });

  const shown = () => [...row.querySelectorAll("diffs-container")].map((c) => c.shadowRoot?.textContent ?? "").join(" ");
  await expect.poll(shown).toContain("src/a.ts");

  // Files start collapsed; expand src/a.ts first.
  const toggleBtn = await expect
    .poll(() => {
      for (const btn of row.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) {
        if (btn.getAttribute("aria-label")?.includes("src/a.ts")) return btn;
      }
      return null;
    })
    .not.toBeNull()
    .then(() => {
      for (const btn of row.querySelectorAll<HTMLButtonElement>('button[aria-expanded="false"]')) {
        if (btn.getAttribute("aria-label")?.includes("src/a.ts")) return btn;
      }
      return null;
    });
  await userEvent.click(toggleBtn!);

  await expect.poll(shown).toContain("context-line-30-changed");
  expect(shown()).not.toContain("context-line-20");

  // Pierre renders an expand button inside diffs-container shadowRoot when loadDiffFiles is wired.
  const findExpandBtn = () => {
    for (const container of row.querySelectorAll("diffs-container")) {
      const btn = container.shadowRoot?.querySelector<HTMLButtonElement>("[data-expand-button]");
      if (btn) return btn;
    }
    return null;
  };
  await expect.poll(() => findExpandBtn() !== null, { timeout: 3_000 }).toBe(true);
  findExpandBtn()!.click();

  await expect.poll(() => host.sent.some((f) => f.type === "vcs_diff_file_contents")).toBe(true);
  await expect.poll(shown).toContain("context-line-20");
});

const LINKED_PR = {
  host: "github.com", repository: "goat-si/goat", number: 4630, url: "https://github.com/goat-si/goat/pull/4630",
  state: "open", title: "C-3b UI", headBranch: "feature", baseBranch: "main", isDraft: false,
} as NonNullable<ThreadCard["pullRequests"]>[number];
const scopeItem = (label: string) =>
  [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((n) => n.textContent?.trim().startsWith(label));

it("Pull request reads the pr scope of the linked pull request and reads it again when the host's refresh epoch moves", async () => {
  const { host, row } = mount("t-changes-pr", "open", { pullRequests: [LINKED_PR] }, (h) => { h.prTracking = true; });
  const trigger = await expect.poll(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await expect.poll(() => trigger.textContent).toBe("Branch vs base");
  await userEvent.click(trigger);
  const item = await expect.poll(() => scopeItem("Pull request")).toBeDefined().then(() => scopeItem("Pull request")!);
  expect(item.getAttribute("aria-disabled")).not.toBe("true");
  // The menu keeps v1's order and adds the pull request after Branch vs base.
  expect([...document.querySelectorAll('[role="menuitemradio"]')].map((n) => n.textContent?.trim()).slice(0, 7))
    .toEqual(["This turn", "Thread", "Uncommitted", "Staged", "Unstaged", "Branch vs base", "Pull request #4630"]);
  await userEvent.click(item);
  await expect.poll(() => diffs(host).some((f) => f.scope === "pr" && f.threadId === "t-changes-pr")).toBe(true);
  expect(diffs(host).find((f) => f.scope === "pr")!.baseRef).toBeUndefined();
  await expect.poll(() => trigger.textContent).toBe("Pull request #4630");
  // The header names the range the host read (its head against its base); there is no base picker for a pull request.
  await expect.poll(() => row.querySelector('[aria-label="Comparing feature against origin/main"]') !== null).toBe(true);
  expect(row.querySelector('[aria-label^="Change comparison target."]')).toBeNull();
  // Each file's patch is its own read over the listed commit range.
  await expect.poll(() => new Set(patches(host).filter((f) => f.from === FROM && f.to === TO).map((f) => f.paths[0])))
    .toEqual(new Set(FILES.map((f) => f.path)));
  const shown = () => [...row.querySelectorAll("diffs-container")].map((c) => c.shadowRoot?.textContent ?? "").join(" ");
  await expect.poll(shown).toContain("src/new.ts");
  expect(localStorage.getItem("goat:diff-panel-state:v1")).toContain('"pr"');

  // The host's pull request refresh feed moves: the pr list is read again, with no polling in between.
  await expect.poll(() => host.sent.some((f) => f.type === "subscribe_pull_request_refreshes")).toBe(true);
  const prReads = () => diffs(host).filter((f) => f.scope === "pr").length;
  host.emitRefresh(10);
  const settled = prReads();
  host.emitRefresh(10);
  host.range = { from: TO, to: "3".repeat(40) };
  host.emitRefresh(11);
  await expect.poll(prReads).toBeGreaterThan(settled);
  await expect.poll(() => patches(host).some((f) => f.to === "3".repeat(40))).toBe(true);
});

it("Pull request is disabled with its reason when the thread has no linked pull request", async () => {
  const { host, row } = mount("t-changes-pr-none");
  const trigger = await expect.poll(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')).not.toBeNull()
    .then(() => row.querySelector<HTMLElement>('[aria-label^="Diff scope:"]')!);
  await userEvent.click(trigger);
  const item = await expect.poll(() => scopeItem("Pull request")).toBeDefined().then(() => scopeItem("Pull request")!);
  expect(item.getAttribute("aria-disabled")).toBe("true");
  expect(item.textContent).toContain("No linked pull request");
  await userEvent.click(item, { force: true });
  expect(diffs(host).some((f) => f.scope === "pr")).toBe(false);
});

it("a pr scope the host cannot compare shows the host's reason and ways out", async () => {
  useDiffPanelStore.setState({ byThreadKey: { [scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-changes-pr-gone")))]: { kind: "pr" } }, branchBaseRefByThreadKey: {} });
  const message = "The pull request #4630 head branch 'feature' is not in this clone.";
  const { host, row } = mount("t-changes-pr-gone", "open", { pullRequests: [LINKED_PR] }, (h) => { h.prUnavailable = message; });
  await expect.poll(() => diffs(host).some((f) => f.scope === "pr")).toBe(true);
  const status = await expect.poll(() => row.querySelector<HTMLElement>("[data-diff-panel-pr-unavailable]")).not.toBeNull()
    .then(() => row.querySelector<HTMLElement>("[data-diff-panel-pr-unavailable]")!);
  expect(status.textContent).toContain("Pull request comparison unavailable");
  expect(status.textContent).toContain(message);
  const uncommitted = [...status.querySelectorAll("button")].find((b) => b.textContent?.includes("View uncommitted changes"));
  expect(uncommitted).toBeDefined();
  await userEvent.click(uncommitted!);
  await expect.poll(() => diffs(host).some((f) => f.scope === "uncommitted")).toBe(true);
});


/** The first element matching selector, looking inside the diff viewer's shadow roots too. */
function deepQuery(root: ParentNode, selector: string, matches: (element: Element) => boolean): HTMLElement | null {
  for (const element of root.querySelectorAll("*")) {
    if (element.matches(selector) && matches(element)) return element as HTMLElement;
    const inner = element.shadowRoot && deepQuery(element.shadowRoot, selector, matches);
    if (inner) return inner;
  }
  return null;
}

it.each([
  ["the main thread's folder", "/work/repo", "src/a.ts"],
  ["its own folder", "/work/side-tree", "/work/side-tree/src/a.ts"],
])("a side chat's diff reads that thread and opens its files in the panel on screen, from %s", async (_name, sideCwd, opened) => {
  await page.viewport(1280, 800);
  const main = rightPanelThreadRef("t-main");
  const side = makeCard("t-side", { sideChatOf: "t-main", engine: { provider: "codex", model: "gpt-5", cwd: sideCwd } } as unknown as Partial<ThreadCard>);
  useDiffPanelStore.getState().selectTurn(rightPanelThreadRef("t-side"), RunId.make("run-1"));
  useRightPanelStore.getState().openDiff(main, "t-side");
  const { host, row } = mount("t-main", "open", {}, undefined, {
    cards: [side],
    render: (container) => <V1ThreadRightPanel threadId="t-main" cwd="/work/repo" container={container} />,
  });
  await expect.poll(() => diffs(host).at(-1)).toMatchObject({ scope: "turn", threadId: "t-side", runId: "run-1" });
  await expect.poll(() => deepQuery(row, "[data-title]", (element) => element.textContent === "src/a.ts")).not.toBeNull();
  // The timeline offers no restore in a side chat, and neither does its diff here.
  expect(row.querySelector("[data-changes-rollback-turn]")).toBeNull();
  deepQuery(row, "[data-title]", (element) => element.textContent === "src/a.ts")!.click();
  await expect.poll(() => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, main).activeSurfaceId).toBe("file:" + opened);
  expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-side")).surfaces).toEqual([]);
});

const baseName = (row: HTMLElement) => row.querySelector<HTMLElement>('[aria-label^="Change comparison target"] span');
const toolNames = (root: ParentNode, attribute: string) => [...root.querySelectorAll(`[${attribute}]`)].map((node) => node.getAttribute(attribute));
const stripTools = (row: HTMLElement) => toolNames(row, "data-diff-toolbar-slot");
const menuTools = () => toolNames(document, "data-diff-toolbar-item");
const moreTools = (row: HTMLElement) => row.querySelector<HTMLElement>("[data-diff-toolbar-more]");
const ALL_TOOLS = ["refresh", "collapse", "stacked", "split", "wrap", "whitespace", "tests", "tree"];

// The right panel's default width, and a narrow one.
for (const width of [540, 360]) {
  it(`shows the base branch in full in a ${width}px panel, and moves nothing while the diff loads`, async () => {
    const { host, row } = mount(`t-base-name-${width}`, "open", undefined, (vcs) => {
      vcs.holdDiff = true;
      vcs.refs = { baseRef: "origin/main", headRef: "feature/a-long-head-branch-name" };
    });
    row.style.width = `${width}px`;
    await expect.poll(() => row.querySelector("[data-diff-toolbar]")).not.toBeNull();
    await expect.poll(() => diffs(host).length).toBeGreaterThan(0);
    const place = () => [...row.querySelectorAll<HTMLElement>("[data-diff-toolbar] button")].map((node) => Math.round(node.getBoundingClientRect().left));
    const before = { tools: stripTools(row), place: place() };
    host.releaseDiff();
    await expect.poll(() => baseName(row)?.textContent).toBe("origin/main");
    await expect.poll(() => row.querySelectorAll("diffs-container").length).toBeGreaterThan(0);
    expect({ tools: stripTools(row), place: place() }).toEqual(before);

    const name = baseName(row)!;
    expect(name.getBoundingClientRect().width).toBeGreaterThan(50);
    expect(name.scrollWidth).toBeLessThanOrEqual(name.clientWidth);
    // Readable means nothing is drawn over it either, and the scope keeps its name.
    const box = name.getBoundingClientRect();
    expect(name.contains(document.elementFromPoint(box.right - 2, box.top + box.height / 2))).toBe(true);
    const scope = row.querySelector<HTMLElement>('[aria-label^="Diff scope:"] span')!;
    expect(scope.scrollWidth).toBeLessThanOrEqual(scope.clientWidth);
    // The tools that stay keep their 28px.
    for (const tool of row.querySelectorAll<HTMLElement>("[data-diff-toolbar] button")) expect(tool.offsetWidth).toBe(28);
  });
}

it("keeps a readable part of a long base branch beside a long head branch", async () => {
  const { row } = mount("t-long-base", "open", undefined, (vcs) => {
    vcs.refs = { baseRef: "origin/release/2026-12-desktop-parity", headRef: "feature/a-long-head-branch-name" };
  });
  for (const width of [900, 720, 540, 470, 400, 360]) {
    row.style.width = `${width}px`;
    await expect.poll(() => baseName(row)?.textContent).toBe("origin/release/2026-12-desktop-parity");
    await expect.poll(() => baseName(row)!.getBoundingClientRect().width, { message: `${width}px` }).toBeGreaterThan(60);
    const chevron = row.querySelector('[aria-label^="Change comparison target"] svg')!.getBoundingClientRect();
    expect(chevron.right, `${width}px`).toBeLessThanOrEqual(row.querySelector("[data-diff-toolbar]")!.getBoundingClientRect().left);
  }
});

it("keeps every tool in place at the default width in a scope without branch names", async () => {
  const { row } = mount("t-worker-tools", "open", { kind: "worker" });
  row.style.width = "540px";
  await expect.poll(() => row.querySelectorAll("diffs-container").length).toBeGreaterThan(0);
  expect(row.querySelector('[aria-label^="Diff scope:"]')?.textContent).toBe("This turn");
  expect(stripTools(row)).toEqual(ALL_TOOLS);
  expect(moreTools(row)).toBeNull();
});

it("holds the tools that do not fit in a menu, in order, with their names and states, and works from the keyboard", async () => {
  const { row } = mount("t-tools-menu");
  row.style.width = "540px";
  await expect.poll(() => row.querySelectorAll("diffs-container").length).toBeGreaterThan(0);
  await expect.poll(() => stripTools(row)).toEqual(["refresh", "collapse"]);

  moreTools(row)!.focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(menuTools).toEqual(["stacked", "split", "wrap", "whitespace", "tests", "tree"]);
  const item = (slot: string) => document.querySelector<HTMLElement>(`[data-diff-toolbar-item="${slot}"]`)!;
  expect(ALL_TOOLS.slice(2).map((slot) => [item(slot).textContent, item(slot).getAttribute("role"), item(slot).getAttribute("aria-checked"), item(slot).hasAttribute("data-disabled")])).toEqual([
    ["Stacked diff view", "menuitemradio", "true", false],
    ["Split diff view", "menuitemradio", "false", false],
    ["Enable diff line wrapping", "menuitemcheckbox", "true", false],
    ["Hide whitespace changes", "menuitemcheckbox", "true", false],
    // No test files in this diff: the tool stays in its place, disabled, as it does in the strip.
    ["Hide test files", "menuitemcheckbox", "false", true],
    ["Show file tree", "menuitemcheckbox", "true", false],
  ]);

  await userEvent.keyboard("{End}");
  await expect.poll(() => document.activeElement).toBe(item("tree"));
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => item("tree").getAttribute("aria-checked")).toBe("false");
  await expect.poll(() => row.querySelector("aside:not([hidden])")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await expect.poll(menuTools).toEqual([]);
  await expect.poll(() => document.activeElement).toBe(moreTools(row));

  // Back in the strip, the tool shows what the menu set.
  row.style.width = "900px";
  await expect.poll(() => stripTools(row)).toEqual(ALL_TOOLS);
  expect(moreTools(row)).toBeNull();
  expect(row.querySelector('[data-diff-toolbar-slot="tree"]')?.getAttribute("aria-pressed")).toBe("false");
});

it("closes the tools menu alone when the Diff panel sits in a popover", async () => {
  const changed = vi.fn();
  mount("t-tools-popover", "open", undefined, undefined, {
    cards: [],
    render: () => (
      <Popover defaultOpen onOpenChange={changed}>
        <PopoverTrigger>Changes</PopoverTrigger>
        <PopoverPopup>
          <div data-test-panel="" style={{ display: "flex", flexDirection: "column", width: "320px", height: "400px" }}>
            <V1ChangesSurface threadId="t-tools-popover" cwd="/work/repo" visible />
          </div>
        </PopoverPopup>
      </Popover>
    ),
  });
  const panel = () => document.querySelector<HTMLElement>("[data-test-panel]");
  await expect.poll(() => panel() && moreTools(panel()!)).not.toBeNull();
  const more = moreTools(panel()!)!;

  await userEvent.click(more);
  await expect.poll(menuTools).toEqual(ALL_TOOLS);
  await userEvent.click(document.querySelector('[data-diff-toolbar-item="wrap"]')!);
  await userEvent.keyboard("{Escape}");
  await expect.poll(menuTools).toEqual([]);
  await expect.poll(() => document.activeElement).toBe(more);

  // An action closes the menu, and only the menu.
  await userEvent.click(more);
  await expect.poll(menuTools).toEqual(ALL_TOOLS);
  await userEvent.click(document.querySelector('[data-diff-toolbar-item="refresh"]')!);
  await expect.poll(menuTools).toEqual([]);
  expect(panel()).not.toBeNull();
  expect(changed).not.toHaveBeenCalled();
});

it("names the tools in the chosen language", async () => {
  setWebLocaleForTest("ko");
  cleanups.push(() => setWebLocaleForTest("en"));
  const { row } = mount("t-tools-ko");
  row.style.width = "360px";
  await expect.poll(() => baseName(row)?.textContent).toBe("origin/main");
  await expect.poll(() => moreTools(row)?.getAttribute("aria-label")).toBe("diff 도구 더 보기");
  await userEvent.click(moreTools(row)!);
  await expect.poll(menuTools).toEqual(ALL_TOOLS);
  const names = [...document.querySelectorAll<HTMLElement>("[data-diff-toolbar-item]")];
  // Files start collapsed, so the second tool offers to expand them once they are listed.
  await expect.poll(() => names.map((node) => node.textContent)).toEqual(["diff 새로 고침", "모든 파일 펼치기", "diff 위아래로 보기", "diff 나란히 보기", "diff 줄 바꿈 켜기", "공백 변경 숨기기", "테스트 파일 숨기기", "파일 트리 표시"]);
  for (const node of names) expect(node.scrollWidth).toBeLessThanOrEqual(node.clientWidth);
});
