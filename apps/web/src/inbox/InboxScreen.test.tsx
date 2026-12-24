// @vitest-environment jsdom
// Master-Detail Inbox tests: fleet-scale remote/outdated rows, SubscribeInbox routing/escalations,
// inline Decisions (Options A-D, descriptions, recommended badge, required profile, keyboard 1-4,
// free-text input, Not now, Submit answer), inline Approvals (Approve / Always allow / Deny),
// inline Questions, search/filter, auto-advance, empty state, and InboxMode shell integration.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, describe, expect, it, vi } from "vitest";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { InboxMode } from "./InboxMode.tsx";
import { InboxScreen, useInboxSummary } from "./InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-06T01:15:00Z");

const waitingCard = (id: string, at: string, machine?: { nodeId: string; name: string }): ThreadCard => ({
  ...blankCard(id, "thread", "Thread " + id, at, { botId: null, parent: null, model: "m", cwd: "/tmp/repo" }),
  status: "needs_you",
  openAsks: 1,
  needsYou: { kind: "approval", summary: "Approve " + id } as ThreadCard["needsYou"],
  ...(machine ? { machine } : {}),
});

let uninstallPort: (() => void) | null = null;

afterEach(() => {
  uninstallPort?.();
  uninstallPort = null;
  setGoat2InboxSource(null);
  document.body.innerHTML = "";
});

function setNativeTextareaValue(textarea: HTMLTextAreaElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  setter?.call(textarea, value);
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
}

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

// The surfaces these tests render are deferred chunks (P4-C); production preloads them after the first frame.
beforeAll(loadDeferredSurfaces);

describe("InboxScreen at fleet scale", () => {
  it("presents the same plain summary to sighted and screen reader users", () => {
    const card = { ...waitingCard("child", "2026-12-05T00:00:00Z"),
      needsYou: { kind: "approval" as const, summary: "**검토** [PR](url) check || stop __dirname" } };
    setGoat2InboxSource({ connected: true, waiting: [], unwatched: [card.id], cards: { child: card }, threads: {} });
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(createElement(InboxScreen, { onOpenThread: vi.fn() })));
      const row = container.querySelector("[data-inbox-card]");
      expect(row?.querySelector(".goat2-inbox-row-summary")?.textContent).toBe("검토 PR check || stop __dirname");
      expect(row?.getAttribute("aria-label")).toContain("검토 PR check || stop __dirname");
    } finally {
      act(() => root.unmount());
    }
  });

  it("shows update guidance for an outdated remote peer without clickable row button", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const card = waitingCard("old", "2026-12-05T00:00:00Z", machine);
    const key = threadKey(card.id, machine);
    setGoat2InboxSource({ connected: true, waiting: [], unwatched: [key], outdated: [key], cards: { [key]: card }, threads: {} });
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => root.render(createElement(InboxScreen, { onOpenThread: () => {} })));
    const outdatedRow = container.querySelector("[data-inbox-card]");
    expect(outdatedRow?.textContent).toContain("Update GOAT 2 on Peer to view and answer its requests.");
    expect(container.querySelector("[data-inbox-loading]")).toBeNull();
    expect(outdatedRow?.querySelector("button")).toBeNull();
    act(() => root.unmount());
  });

  it("renders a loaded remote approval in sidebar + detail well and opens the scoped thread via Open thread", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const card = waitingCard("same", "2026-12-05T00:00:00Z", machine);
    const key = threadKey(card.id, machine);
    const open = [{ type: "request.opened", requestId: "req", runId: "r", itemId: null, kind: "approval", summary: "Approve it", at: card.updatedAt }] as unknown as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>["threads"][string]["open"];
    setGoat2InboxSource({ connected: true, waiting: [key], cards: { [key]: card }, threads: { [key]: { open, items: {}, caughtUp: true } } });
    const opened = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: FIXED_NOW }, children: createElement(InboxScreen, { onOpenThread: opened }) })));
    const row = container.querySelector("[data-inbox-item]") as HTMLButtonElement | null;
    expect(row).not.toBeNull();
    expect(row?.textContent).toContain("Thread same");
    expect(row?.textContent).toContain("On Peer");
    act(() => row?.click());
    const openBtn = container.querySelector("[data-inbox-open-thread]") as HTMLButtonElement | null;
    expect(openBtn).not.toBeNull();
    act(() => openBtn?.click());
    expect(opened).toHaveBeenCalledWith(key);
    act(() => root.unmount());
    client.close();
  });

  it("lists one row per unloaded waiting thread of 100 machines, names the machine and opens the thread from detail", () => {
    const cards: Record<string, ThreadCard> = {};
    const unwatched: string[] = [];
    for (let m = 0; m < 100; m++) {
      const machine = { nodeId: "node-" + String(m).padStart(3, "0"), name: "Worker " + m };
      const card = waitingCard("remote-" + m, "2026-12-05T00:" + String(m % 60).padStart(2, "0") + ":00Z", machine);
      const key = threadKey(card.id, machine);
      cards[key] = card;
      unwatched.push(key);
    }
    const local = waitingCard("local-overflow", "2026-12-05T01:00:00Z");
    local.openAsks = 3;
    cards[local.id] = local;
    unwatched.push(local.id);
    setGoat2InboxSource({ connected: true, waiting: [], unwatched, cards, threads: {} });

    const opened = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(createElement(InboxScreen, { onOpenThread: opened }));
    });
    const rows = container.querySelectorAll("[data-inbox-card]");
    expect(rows).toHaveLength(101);
    expect(container.querySelector("[data-inbox-empty]")).toBeNull();
    expect(container.textContent).toContain("103 items");
    expect(container.querySelector('[data-inbox-card="local-overflow"]')?.textContent).toContain("3 requests");
    const remote = container.querySelector('[data-inbox-card="' + CSS.escape(threadKey("remote-7", { nodeId: "node-007" })) + '"]') as HTMLButtonElement;
    expect(remote.textContent).toContain("Thread remote-7");
    expect(remote.textContent).toContain("On Worker 7");
    expect(remote.textContent).toContain("Approve remote-7");
    act(() => remote.click());
    const openBtn = container.querySelector("[data-inbox-open-thread]") as HTMLButtonElement | null;
    expect(openBtn).not.toBeNull();
    act(() => openBtn?.click());
    expect(opened).toHaveBeenCalledWith(threadKey("remote-7", { nodeId: "node-007" }));
    act(() => root.unmount());
  });

  it("renders parent-routed items, excludes them from badge count, and reflects live escalations from SubscribeInbox (B-F09)", () => {
    const personItem = {
      id: "pending:t-person:req-1",
      source: "pending_request" as const,
      kind: "approval" as const,
      counted: true,
      dock: { threadId: "t-person", requestId: "req-1" },
      from: { threadId: "t-person", threadTitle: "Deploy Service" },
      title: "Approve prod deploy",
      context: "kubectl apply",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: true,
      routedTo: "person" as const,
      pending: {
        threadId: "t-person",
        requestId: "req-1",
        questions: [],
        approval: { kind: "command" as const, prompt: "kubectl apply" },
      },
    };
    const parentRoutedItem = {
      id: "pending:t-worker:req-2",
      source: "pending_request" as const,
      kind: "question" as const,
      counted: false,
      dock: { threadId: "t-worker", requestId: "req-2" },
      from: {
        threadId: "t-worker",
        threadTitle: "API Worker",
        parentThreadId: "t-lead",
        parentThreadTitle: "Release Lead",
      },
      title: "Use REST or GraphQL?",
      context: "Schema choice",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T00:55:00Z",
      updatedAt: "2026-12-06T00:55:00Z",
      humanRequired: false,
      routedTo: "parent" as const,
      pending: {
        threadId: "t-worker",
        requestId: "req-2",
        questions: [{ id: "q1", header: "API", question: "Use REST or GraphQL?", options: [] }],
      },
    };

    setGoat2InboxSource({
      connected: true,
      waiting: [],
      cards: {},
      threads: {},
      inbox: { loaded: true, items: [personItem, parentRoutedItem], unavailable: null },
    } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);

    let latestSummary = { count: -1, total: -1 };
    function Harness() {
      latestSummary = useInboxSummary();
      return createElement(InboxScreen, { onOpenThread: () => {} });
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    act(() =>
      root.render(
        createElement(HostProvider, {
          value: { client, desktop: false, build: null, now: FIXED_NOW },
          children: createElement(Harness),
        }),
      ),
    );

    expect(latestSummary).toEqual({ count: 1, total: 2 });
    expect(container.querySelector("[data-inbox-loading]")).toBeNull();
    const rows = container.querySelectorAll("[data-inbox-item]");
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain("Deploy Service");
    expect(rows[1]?.textContent).toContain("API Worker");
    expect(rows[1]?.textContent).toContain("Release Lead");
    // Selecting parent-routed item displays parent-handling banner in detail well
    act(() => (rows[1] as HTMLButtonElement).click());
    expect(container.querySelector("[data-inbox-parent-handling]")?.textContent).toContain("Release Lead");

    // Parent escalates item to person -> badge count jumps to 2 and escalation metadata renders live
    act(() => {
      setGoat2InboxSource({
        connected: true,
        waiting: [],
        cards: {},
        threads: {},
        inbox: {
          loaded: true,
          items: [
            personItem,
            {
              ...parentRoutedItem,
              counted: true,
              routedTo: "person" as const,
              escalation: {
                by: "Release Lead",
                at: "2026-12-06T01:05:00Z",
                reason: "Needs product owner call",
              },
            },
          ],
          unavailable: null,
        },
      } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);
    });

    expect(latestSummary).toEqual({ count: 2, total: 2 });
    expect(container.querySelector("[data-inbox-escalation]")?.textContent).toContain("Needs product owner call");
    expect(container.querySelector("[data-inbox-escalation]")?.textContent).toContain("Release Lead");

    // Remote SubscribeInbox item renders machine attribution even without a local ThreadCard entry
    const remoteMachine = { nodeId: "peer-tokyo", name: "Tokyo Mac" };
    const opened = vi.fn();
    act(() => {
      setGoat2InboxSource({
        connected: true,
        waiting: [],
        cards: {},
        threads: {},
        inbox: {
          loaded: true,
          items: [
            {
              ...personItem,
              machine: remoteMachine,
              id: "pending:t-remote:req-r9",
              dock: { threadId: "t-remote", requestId: "req-r9" },
              from: { threadId: "t-remote", threadTitle: "Remote Build" },
              pending: {
                threadId: "t-remote",
                requestId: "req-r9",
                questions: [],
                approval: { kind: "command" as const, prompt: "cargo test" },
              },
            },
          ],
          unavailable: null,
        },
      } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);
      root.render(
        createElement(HostProvider, {
          value: { client, desktop: false, build: null, now: FIXED_NOW },
          children: createElement(InboxScreen, { onOpenThread: opened }),
        }),
      );
    });
    const remoteRow = container.querySelector("[data-inbox-item]") as HTMLButtonElement | null;
    expect(remoteRow?.textContent).toContain("Remote Build");
    expect(remoteRow?.textContent).toContain("On Tokyo Mac");
    act(() => (container.querySelector("[data-inbox-open-thread]") as HTMLButtonElement | null)?.click());
    expect(opened).toHaveBeenCalledWith(threadKey("t-remote", remoteMachine));

    act(() => root.unmount());
    client.close();
  });
});

describe("InboxScreen inline Decisions, Approvals, Questions, Search/Filter & Empty state", () => {
  it("renders full Decision options A..D, descriptions, recommended tag, required profile, free-text input, and submits both option and custom text", async () => {
    const resolvedCalls: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({
      resolve: async (body) => {
        resolvedCalls.push(body);
        return { ok: true };
      },
    });

    const decisionThreadCard = waitingCard("t-dec", "2026-12-06T01:00:00Z");
    decisionThreadCard.title = "Grok Bot Archive Test";
    const decisionOpen = {
      type: "request.opened" as const,
      requestId: "req-arch-1",
      runId: "run-1",
      itemId: null,
      kind: "decision" as const,
      summary: "GOAT 2 server archive retention policy",
      context: "Choose how long to keep server-only archive snapshots.",
      requiredProfile: "owner",
      recommended: "opt-a",
      options: [
        { id: "opt-a", label: "Option A", consequence: "Keep 30 days on local NVMe with rolling compaction." },
        { id: "opt-b", label: "Option B", consequence: "Keep 90 days compressed in cold archive." },
        { id: "opt-c", label: "Option C", consequence: "Keep only latest 5 checkpoints per workspace." },
        { id: "opt-d", label: "Option D", consequence: "Disable server archiving completely." },
      ],
      at: "2026-12-06T01:00:00Z",
    };

    const secondApproval = {
      id: "pending:t-app:req-app-1",
      source: "pending_request" as const,
      kind: "approval" as const,
      counted: true,
      dock: { threadId: "t-app", requestId: "req-app-1" },
      from: { threadId: "t-app", threadTitle: "Release Pipeline" },
      title: "pnpm publish --tag next",
      context: "Publishes release candidate",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:05:00Z",
      updatedAt: "2026-12-06T01:05:00Z",
      humanRequired: true,
      routedTo: "person" as const,
      pending: {
        threadId: "t-app",
        requestId: "req-app-1",
        questions: [],
        approval: { kind: "command" as const, prompt: "pnpm publish --tag next" },
      },
    };

    const durableDecisionHostItem = {
      id: "decision:t-dec:req-arch-1",
      source: "decision" as const,
      kind: "decision" as const,
      counted: true,
      dock: { threadId: "t-dec", requestId: "req-arch-1" },
      from: { threadId: "t-dec", threadTitle: "Grok Bot Archive Test" },
      title: decisionOpen.summary,
      context: decisionOpen.context,
      options: decisionOpen.options,
      recommended: "opt-a",
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: true,
      routedTo: "person" as const,
    };

    setGoat2InboxSource({
      connected: true,
      waiting: ["t-dec"],
      cards: { "t-dec": decisionThreadCard },
      threads: { "t-dec": { open: [decisionOpen as never], items: {}, caughtUp: true } },
      inbox: { loaded: true, items: [durableDecisionHostItem, secondApproval], unavailable: null },
    } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    act(() =>
      root.render(
        createElement(HostProvider, {
          value: { client, desktop: false, build: null, now: FIXED_NOW },
          children: createElement(InboxScreen, { onOpenThread: () => {} }),
        }),
      ),
    );

    // Verify full decision card rendered inline
    expect(container.querySelector("[data-inbox-required-profile='owner']")?.textContent).toContain("Required profile: owner");
    const optionButtons = container.querySelectorAll("[data-inbox-option]");
    expect(optionButtons).toHaveLength(4);
    expect(optionButtons[0]?.textContent).toContain("Option A");
    expect(optionButtons[0]?.textContent).toContain("Recommended");
    expect(optionButtons[0]?.textContent).toContain("Keep 30 days on local NVMe with rolling compaction.");
    expect(optionButtons[3]?.textContent).toContain("Option D");
    expect(optionButtons[3]?.textContent).toContain("Disable server archiving completely.");

    // Submit starts disabled until an option or free text is entered
    const submitBtn = container.querySelector("[data-inbox-submit]") as HTMLButtonElement;
    expect(submitBtn.disabled).toBe(true);

    // Keyboard shortcut '2' selects Option B
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true }));
    });
    expect(optionButtons[1]?.getAttribute("aria-checked")).toBe("true");
    expect(submitBtn.disabled).toBe(false);

    // Typing free text switches submission to custom text
    const freeText = container.querySelector("[data-inbox-free-text]") as HTMLTextAreaElement;
    expect(freeText.placeholder).toContain("Type your own answer");
    act(() => setNativeTextareaValue(freeText, "Keep 14 days then prune automatically"));
    expect(optionButtons[1]?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      submitBtn.click();
    });
    expect(resolvedCalls[0]).toEqual({
      threadId: "t-dec",
      requestId: "req-arch-1",
      outcome: "answered",
      text: "Keep 14 days then prune automatically",
    });

    // Auto-advanced to the next waiting item (Release Pipeline approval)
    expect(container.querySelector("[data-inbox-approval-card='req-app-1']")).not.toBeNull();
    expect(container.querySelector("[data-inbox-approval-detail]")?.textContent).toContain("pnpm publish --tag next");

    // Re-select Decision and submit Option C via radio button
    const rows = container.querySelectorAll("[data-inbox-item]");
    act(() => (rows[0] as HTMLButtonElement).click());
    const optC = container.querySelector("[data-inbox-option='opt-c']") as HTMLButtonElement;
    act(() => optC.click());
    await act(async () => {
      (container.querySelector("[data-inbox-submit]") as HTMLButtonElement).click();
    });
    expect(resolvedCalls[1]).toEqual({
      threadId: "t-dec",
      requestId: "req-arch-1",
      outcome: "decided",
      optionId: "opt-c",
    });

    // Clicking Not now on Approval skips to next item without resolving on host
    const callsBeforeSkip = resolvedCalls.length;
    act(() => (container.querySelector("[data-inbox-not-now]") as HTMLButtonElement).click());
    expect(resolvedCalls).toHaveLength(callsBeforeSkip);

    act(() => root.unmount());
    client.close();
  });

  it("renders and submits Approvals (Approve / Always allow / Deny) and Questions inline, plus search, filter, and empty state", async () => {
    const resolvedCalls: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({
      resolve: async (body) => {
        resolvedCalls.push(body);
        return { ok: true };
      },
    });

    const approvalItem = {
      id: "pending:t-app:req-app",
      source: "pending_request" as const,
      kind: "approval" as const,
      counted: true,
      dock: { threadId: "t-app", requestId: "req-app" },
      from: { threadId: "t-app", threadTitle: "DB Migration" },
      title: "Run alembic upgrade head",
      context: "Applies pending schema migration",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: true,
      routedTo: "person" as const,
      pending: {
        threadId: "t-app",
        requestId: "req-app",
        questions: [],
        approval: { kind: "command" as const, prompt: "alembic upgrade head" },
      },
    };
    const questionItem = {
      id: "pending:t-q:req-q",
      source: "pending_request" as const,
      kind: "question" as const,
      counted: true,
      dock: { threadId: "t-q", requestId: "req-q" },
      from: { threadId: "t-q", threadTitle: "Frontend Polish" },
      title: "Which theme token set should we target?",
      context: "",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open" as const,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:02:00Z",
      updatedAt: "2026-12-06T01:02:00Z",
      humanRequired: true,
      routedTo: "person" as const,
      pending: {
        threadId: "t-q",
        requestId: "req-q",
        questions: [
          {
            id: "theme_q",
            header: "Theme",
            question: "Which theme token set should we target?",
            options: [
              { label: "Carbon", description: "Neutral carbon light + OLED dark" },
              { label: "Legacy", description: "Previous palette" },
            ],
            multiSelect: false,
            allowCustomAnswer: true,
          },
        ],
      },
    };

    setGoat2InboxSource({
      connected: true,
      waiting: [],
      cards: {},
      threads: {},
      inbox: { loaded: true, items: [approvalItem, questionItem], unavailable: null },
    } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    act(() =>
      root.render(
        createElement(HostProvider, {
          value: { client, desktop: false, build: null, now: FIXED_NOW },
          children: createElement(InboxScreen, { onOpenThread: () => {} }),
        }),
      ),
    );

    // Filter to Questions only
    act(() => (container.querySelector("[data-inbox-filter='questions']") as HTMLButtonElement).click());
    expect(container.querySelectorAll("[data-inbox-item]")).toHaveLength(1);
    expect(container.querySelector("[data-inbox-question-card='req-q']")).not.toBeNull();

    // Select option "Carbon" and submit Question
    act(() => (container.querySelector("[data-inbox-option='Carbon']") as HTMLButtonElement).click());
    await act(async () => {
      (container.querySelector("[data-inbox-submit]") as HTMLButtonElement).click();
    });
    expect(resolvedCalls[0]).toEqual({
      threadId: "t-q",
      requestId: "req-q",
      outcome: "answered",
      answers: { theme_q: "Carbon" },
    });

    // Switch back to All, search for "Migration", and click Approve
    act(() => (container.querySelector("[data-inbox-filter='all']") as HTMLButtonElement).click());
    const searchInput = container.querySelector("[data-inbox-search]") as HTMLInputElement;
    act(() => setNativeInputValue(searchInput, "Migration"));
    expect(container.querySelectorAll("[data-inbox-item]")).toHaveLength(1);
    await act(async () => {
      (container.querySelector("[data-inbox-approval-action='accept']") as HTMLButtonElement).click();
    });
    expect(resolvedCalls[1]).toEqual({
      threadId: "t-app",
      requestId: "req-app",
      outcome: "accept",
    });

    // Search with no matches shows filtered empty state & Clear filters resets
    act(() => setNativeInputValue(searchInput, "nonexistent-xyz"));
    expect(container.querySelector("[data-inbox-filtered-empty]")).not.toBeNull();
    const railList = container.querySelector("[data-inbox-sidebar] .goat2-inbox-list-scroll");
    expect(Array.from(railList!.querySelectorAll("p"), (p) => p.textContent)).toEqual(["No matches"]);
    expect(railList?.querySelector("button")?.textContent).toBe("Clear filters");
    act(() => (container.querySelector("[data-inbox-clear-filters]") as HTMLButtonElement).click());
    expect(container.querySelectorAll("[data-inbox-item]")).toHaveLength(2);

    // An empty inbox stays one line in every category.
    act(() => {
      setGoat2InboxSource({
        connected: true,
        waiting: [],
        cards: {},
        threads: {},
        inbox: { loaded: true, items: [], unavailable: null },
      });
    });
    expect(container.querySelector("[data-inbox-empty]")?.textContent).toContain("All caught up");
    for (const filter of ["all", "decisions", "approvals", "questions"]) {
      act(() => container.querySelector<HTMLButtonElement>(`[data-inbox-filter="${filter}"]`)!.click());
      expect(railList?.textContent).toBe("Nothing waiting on you.");
    }

    act(() => root.unmount());
    client.close();
  });

  it.each([
    ["1", "Resend", "resend"],
    ["2", "Drop", "dropped"],
  ])("answers a failed engine start with key %s (%s) as outcome %s, without its thread loaded", async (key, label, outcome) => {
    const resolvedCalls: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({ resolve: async (body) => { resolvedCalls.push(body); return { ok: true }; } });
    setGoat2InboxSource({
      connected: true, waiting: [], cards: {}, threads: {},
      inbox: { loaded: true, unavailable: null, items: [{
        id: "pending:t-r:resend:r1", source: "pending_request", kind: "resend", counted: true,
        dock: { threadId: "t-r", requestId: "resend:r1" }, from: { threadId: "t-r", threadTitle: "Release train" },
        title: "The engine could not start. Retry or drop?", context: "Codex is not signed in.", options: [], recommended: null,
        expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: "2026-12-06T01:00:00Z", updatedAt: "2026-12-06T01:00:00Z",
        humanRequired: false, routedTo: "person", pending: { threadId: "t-r", requestId: "resend:r1", questions: [] },
      }] },
    } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
    act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: FIXED_NOW }, children: createElement(InboxScreen, { onOpenThread: () => {} }) })));

    const card = container.querySelector("[data-inbox-question-card='resend:r1']")!;
    expect(card.textContent).toContain("Codex is not signed in.");
    expect([...card.querySelectorAll("[data-inbox-option]")].map((o) => o.getAttribute("data-inbox-option"))).toEqual(["Resend", "Drop"]);
    expect(card.querySelector("[data-inbox-free-text]")).toBeNull();
    // The host refuses cancel for a resend, so Dismiss is not offered. Not now only skips it.
    expect(card.querySelector("[data-inbox-dismiss]")).toBeNull();
    expect(card.querySelector("[data-inbox-not-now]")).not.toBeNull();
    const submit = () => card.querySelector<HTMLButtonElement>("[data-inbox-submit]")!;
    expect(submit().disabled).toBe(true);

    act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
    expect(card.querySelector("[data-inbox-option][data-selected='true']")?.getAttribute("data-inbox-option")).toBe(label);
    await act(async () => submit().click());
    expect(resolvedCalls).toEqual([{ threadId: "t-r", requestId: "resend:r1", outcome }]);
    act(() => root.unmount());
    client.close();
  });

  it("mounts InboxMode with unified P.Frame left sidebar + floating detail well", () => {
    setGoat2InboxSource({
      connected: true,
      waiting: [],
      cards: {},
      threads: {},
      inbox: { loaded: true, items: [], unavailable: null },
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() =>
      root.render(
        createElement(InboxMode, {
          top: createElement("div", { "data-test-top": "" }),
          rail: createElement("div", { "data-test-rail": "" }),
          onOpenThread: () => {},
        }),
      ),
    );
    expect(container.querySelector("[data-frame]")).not.toBeNull();
    expect(container.querySelector("[data-sidebar]")).not.toBeNull();
    expect(container.querySelector("[data-inbox-sidebar]")).not.toBeNull();
    expect(container.querySelector("[data-main-well]")).not.toBeNull();
    expect(container.querySelector("[data-inbox-empty]")).not.toBeNull();
    act(() => root.unmount());
  });
});
