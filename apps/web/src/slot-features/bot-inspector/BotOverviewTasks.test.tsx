// @vitest-environment jsdom
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../../host/wire.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import { BotOverviewTasks } from "./BotOverviewTasks.tsx";
import { taskListState } from "../../bot-home/taskListState.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(node);
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function makeTask(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: { threadId: "t-bot", byItemId: `i-${id}` },
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

describe("BotOverviewTasks", () => {
  it("renders a priority-sorted flat list with distinct non-checkmark glyphs on needs_you/failed, remote peer pills, and native buttons", () => {
    const onOpenTask = vi.fn();
    const tasks = [
      makeTask("done-1", { title: "Local done", status: "idle", updatedAt: "2026-12-01T11:00:00Z" }),
      makeTask("run-1", {
        title: "Remote build",
        status: "running",
        activeRunStartedAt: "2026-12-01T11:58:00Z",
        updatedAt: "2026-12-01T11:58:00Z",
        machine: { nodeId: "peer-1", name: "Mac Studio" },
      }),
      makeTask("fail-1", {
        title: "Migration script",
        status: "failed",
        updatedAt: "2026-12-01T11:30:00Z",
        machine: { nodeId: "peer-2", name: "Build Linux" },
      }),
      makeTask("need-1", {
        title: "Approve release",
        status: "needs_you",
        updatedAt: "2026-12-01T11:15:00Z",
      }),
    ];

    const host = render(
      createElement(BotOverviewTasks, {
        tasks,
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask,
      }),
    );

    const rows = [...host.querySelectorAll<HTMLButtonElement>("button[data-task]")];
    // Remote rows carry their machine-scoped store key (threadKey), as the store keys remote cards.
    const FAIL_KEY = threadKey("fail-1", { nodeId: "peer-2" });
    const RUN_KEY = threadKey("run-1", { nodeId: "peer-1" });
    expect(rows.map((r) => r.getAttribute("data-task"))).toEqual(["need-1", FAIL_KEY, RUN_KEY, "done-1"]);
    // All rows are native buttons with zero div[role="button"].
    expect(host.querySelectorAll('div[role="button"]')).toHaveLength(0);
    for (const row of rows) {
      expect(row.tagName).toBe("BUTTON");
      expect(row.type).toBe("button");
    }

    // Distinct status glyphs: NEVER show a checkmark path on failed or needs_you!
    const CHECKMARK_PATH = "M20 6 9 17l-5-5";
    const needGlyph = host.querySelector<HTMLElement>('[data-task="need-1"] [data-task-glyph="needs_you"]');
    const failGlyph = host.querySelector<HTMLElement>(`[data-task='${FAIL_KEY}'] [data-task-glyph="failed"]`);
    const runGlyph = host.querySelector<HTMLElement>(`[data-task='${RUN_KEY}'] [data-task-glyph="running"]`);
    const doneGlyph = host.querySelector<HTMLElement>('[data-task="done-1"] [data-task-glyph="done"]');

    expect(needGlyph).not.toBeNull();
    expect(failGlyph).not.toBeNull();
    expect(runGlyph).not.toBeNull();
    expect(doneGlyph).not.toBeNull();

    expect(needGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(needGlyph!.innerHTML).toContain("--signal-needs");
    expect(failGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(failGlyph!.innerHTML).toContain("--goat2-danger");
    expect(runGlyph!.innerHTML).not.toContain(CHECKMARK_PATH);
    expect(doneGlyph!.innerHTML).toContain(CHECKMARK_PATH);

    // Remote tasks show quiet peer pill; local tasks show none.
    expect(host.querySelector('[data-task="need-1"] [data-task-peer]')).toBeNull();
    expect(host.querySelector('[data-task="done-1"] [data-task-peer]')).toBeNull();
    expect(host.querySelector(`[data-task='${FAIL_KEY}'] [data-task-peer]`)?.textContent).toBe("Build Linux");
    expect(host.querySelector(`[data-task='${RUN_KEY}'] [data-task-peer]`)?.textContent).toBe("Mac Studio");

    // Clicking a task row invokes onOpenTask with its store key (machine-scoped for a remote task).
    act(() => {
      rows[1]!.click();
    });
    expect(onOpenTask).toHaveBeenCalledWith(FAIL_KEY);
  });

  it("collapses done rows after 2 behind 'Show N done' / 'Hide done' in EN and KO while keeping active rows visible", () => {
    const tasks = [
      makeTask("need-1", { status: "needs_you", updatedAt: "2026-12-01T11:00:00Z" }),
      makeTask("run-1", { status: "running", updatedAt: "2026-12-01T11:05:00Z" }),
      ...Array.from({ length: 8 }, (_, idx) =>
        makeTask(`done-${idx + 1}`, {
          status: "idle",
          updatedAt: `2026-12-01T10:${String(idx + 10).padStart(2, "0")}:00Z`,
        }),
      ),
    ];

    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks,
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );

    // 2 active rows + first 2 newest done rows = 4 visible initially.
    const initialRows = [...host.querySelectorAll<HTMLButtonElement>("button[data-task]")];
    expect(initialRows).toHaveLength(4);
    expect(initialRows.map((r) => r.getAttribute("data-task"))).toEqual([
      "need-1",
      "run-1",
      "done-8",
      "done-7",
    ]);

    const toggle = host.querySelector<HTMLButtonElement>("button[data-tasks-done-toggle]");
    expect(toggle).not.toBeNull();
    expect(toggle?.textContent).toBe("Show 6 done");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    // Expand all done rows.
    act(() => {
      toggle!.click();
    });
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(10);
    expect(toggle?.textContent).toBe("Hide done");
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");

    // Switch locale to Korean and verify localized labels.
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(toggle?.textContent).toBe("완료된 작업 접기");
    act(() => {
      toggle!.click();
    });
    expect(toggle?.textContent).toBe("완료된 작업 6개 더 보기");
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(4);
  });

  it("names ledger states on the rows when the host keeps the work ledger (PRD part7/multi-bot right panel Work, S5)", () => {
    setWebLocaleForTest("en");
    const running = (id: string) => makeTask(id, { status: "running", activeRunId: "r-" + id, activeRunStartedAt: "2026-12-01T11:30:00Z", updatedAt: "2026-12-01T11:40:00Z" });
    const work = [
      { workKey: "a", threadId: "a", title: "Task a", state: "working", since: "2026-12-01T11:30:00Z", deliverables: { done: 1, total: 3 } },
      { workKey: "b", threadId: "b", title: "Task b", state: "no_progress", since: "2026-12-01T11:40:00Z" },
      { workKey: "c", threadId: "c", title: "Task c", state: "waiting_reset", since: "2026-12-01T11:50:00Z", resumeAt: "2026-12-01T15:00:00Z" },
      { workKey: "changelog", title: "Write the changelog", state: "queued", since: "2026-12-01T11:55:00Z" },
    ] as const;
    const host = render(createElement(BotOverviewTasks, { tasks: [running("a"), running("b"), running("c")], work, now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    const row = (key: string) => host.querySelector<HTMLElement>(`[data-task="${key}"]`)!;
    expect(row("a").textContent).toContain("1/3 deliverables");
    expect(row("b").textContent).toContain("No progress · 20m");
    expect(row("b").getAttribute("aria-label")).toContain("No progress · 20m");
    expect(row("b").querySelector('[data-task-glyph="no_progress"]')).not.toBeNull();
    expect(row("c").textContent).toContain("Waiting for usage reset · resumes");
    const queued = host.querySelector<HTMLElement>('[data-task-queued="changelog"]')!;
    expect(queued.textContent).toContain("Write the changelog");
    expect(queued.textContent).toContain("Queued");
    expect(queued.tagName).not.toBe("BUTTON");

    cleanup?.();
    cleanup = null;
    const plain = render(createElement(BotOverviewTasks, { tasks: [running("b")], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    expect(plain.textContent).not.toContain("No progress");
  });

  it("a usage-limited task the host holds for its reset says so instead of Needs you; ledger rows without a card still show (review P1/P2)", () => {
    setWebLocaleForTest("en");
    const limited = makeTask("u", { status: "needs_you", needsYou: { kind: "question", summary: "Usage limit reached" }, updatedAt: "2026-12-01T11:50:00Z" } as Partial<ThreadCard>);
    const asking = makeTask("q", { status: "needs_you", needsYou: { kind: "question", summary: "Which branch?" }, updatedAt: "2026-12-01T11:45:00Z" } as Partial<ThreadCard>);
    const work = [
      { workKey: "u", threadId: "u", title: "Task u", state: "waiting_reset", since: "2026-12-01T11:50:00Z", deliverables: { done: 2, total: 4 } },
      { workKey: "q", threadId: "q", title: "Task q", state: "waiting_for_you", since: "2026-12-01T11:45:00Z" },
      { workKey: "gone", threadId: "t-elsewhere", title: "Index the docs", state: "no_progress", since: "2026-12-01T11:30:00Z", machine: "mac-studio" },
    ] as const;
    const host = render(createElement(BotOverviewTasks, { tasks: [limited, asking], work, now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    const u = host.querySelector<HTMLElement>('[data-task="u"]')!;
    expect(u.textContent).toContain("Waiting for usage reset");
    expect(u.textContent).not.toContain("Needs you");
    expect(u.getAttribute("aria-label")).toContain("2/4 deliverables");
    expect(host.querySelector<HTMLElement>('[data-task="q"]')!.textContent).toContain("Needs you");
    const orphan = host.querySelector<HTMLElement>('[data-task-ledger="gone"]')!;
    expect(orphan.textContent).toContain("Index the docs");
    expect(orphan.textContent).toContain("No progress · 30m");
    expect(orphan.textContent).toContain("mac-studio");
  });

  it("does not put a local ledger row on a remote card with the same id (review P2)", () => {
    setWebLocaleForTest("en");
    const remote = makeTask("same", { status: "running", activeRunId: "r1", activeRunStartedAt: "2026-12-01T11:30:00Z", machine: { nodeId: "n-2", name: "lidge" } } as Partial<ThreadCard>);
    const work = [{ workKey: "same", threadId: "same", title: "Local twin", state: "no_progress", since: "2026-12-01T11:30:00Z", machine: "cc-09" }] as const;
    const host = render(createElement(BotOverviewTasks, { tasks: [remote], work, now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    const key = threadKey("same", { nodeId: "n-2", name: "lidge" } as ThreadCard["machine"]);
    const remoteRow = [...host.querySelectorAll<HTMLElement>("[data-task]")].find((el) => el.dataset.task === key)!;
    expect(remoteRow.textContent).not.toContain("No progress");
    expect(host.querySelector('[data-task-ledger="same"]')?.textContent).toContain("Local twin");
  });

  it("a running card the ledger says waits for the person reads Needs you (ledger review P2)", () => {
    setWebLocaleForTest("en");
    const card = makeTask("ask", { status: "running", activeRunId: "r-ask", activeRunStartedAt: "2026-12-01T11:30:00Z" });
    const work = [{ workKey: "ask", threadId: "ask", title: "Task ask", state: "waiting_for_you", since: "2026-12-01T11:55:00Z" }] as const;
    const host = render(createElement(BotOverviewTasks, { tasks: [card], work, now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    const row = host.querySelector<HTMLElement>('[data-task="ask"]')!;
    expect(row.textContent).toContain("Needs you");
    expect(row.querySelector('[data-task-glyph="needs_you"]')).not.toBeNull();
  });

  it("names a task stopped by a tools change on its row and in its spoken name; a plain done row does not (PRD part7/index done-condition 2)", () => {
    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [
          makeTask("tools", { status: "idle", latestRunOutcome: "tools_changed", latestRunReason: "Stopped: Scout's tools changed", updatedAt: "2026-12-01T11:50:00Z" }),
          makeTask("done", { status: "idle", latestRunOutcome: "completed", updatedAt: "2026-12-01T11:40:00Z" }),
        ],
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
        listState: "ready",
      }),
    );
    const stopped = host.querySelector<HTMLElement>('[data-task="tools"]')!;
    expect(stopped.textContent).toContain("Stopped: tools changed");
    expect(stopped.getAttribute("aria-label")).toContain("Stopped: tools changed");
    const done = host.querySelector<HTMLElement>('[data-task="done"]')!;
    expect(done.textContent).not.toContain("Stopped");
  });

  it("renders localized empty state and App.tsx omits the dead Planned routines placeholder from Bot Home Overview", () => {
    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [],
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );
    expect(host.querySelector("[data-tasks-empty]")?.textContent).toBe("No tasks yet.");

    // The app shell is App.tsx and the modules it re-exports from src/app/.
    const appDir = path.resolve(import.meta.dirname, "../../app");
    const appSource = [path.resolve(import.meta.dirname, "../../App.tsx"), ...readdirSync(appDir).filter((f) => f.endsWith(".tsx")).map((f) => path.join(appDir, f))]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    expect(appSource).not.toContain('<Planned id="routines"');
    expect(appSource).not.toContain("<P.RoutinesSection");
  });

  it("shows a task's times in the interface language", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [
          makeTask("t-run-ko", { status: "running", activeRunStartedAt: "2026-12-01T11:55:48Z" }),
          makeTask("t-still-ko", { status: "running", activeRunStartedAt: "2026-12-01T11:00:00Z" }),
        ],
        work: [{ workId: "w-1", threadId: "t-still-ko", state: "no_progress", since: "2026-12-01T10:50:00Z", title: "Still" }] as never,
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );
    expect(host.querySelector('[data-task="t-run-ko"] [data-task-meta]')?.textContent).toContain("4분 12초");
    expect(host.querySelector('[data-task="t-still-ko"] [data-task-meta]')?.textContent).toContain("1시간 10분");
  });

  it("changes a task's times with the language while the list is open", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("en");
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [makeTask("t-run-live", { status: "running", activeRunStartedAt: "2026-12-01T11:55:48Z" })],
        now: new Date("2026-12-01T12:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );
    const meta = () => host.querySelector('[data-task="t-run-live"] [data-task-meta]')?.textContent;
    expect(meta()).toContain("4m 12s");
    act(() => setWebLocaleForTest("ko"));
    expect(meta()).toContain("4분 12초");
    act(() => setWebLocaleForTest("en"));
    expect(meta()).toContain("4m 12s");
  });

  it("ticks elapsed duration every second while a running row exists and does not tick when idle", () => {
    vi.useFakeTimers();
    try {
      setWebLocaleForTest("en");
      const now = new Date("2026-12-01T12:00:10Z");
      const host = render(
        createElement(BotOverviewTasks, {
          tasks: [
            makeTask("t-run-live", {
              title: "Live worker",
              status: "running",
              activeRunStartedAt: "2026-12-01T12:00:05Z",
              updatedAt: "2026-12-01T12:00:10Z",
            }),
          ],
          now,
          onOpenTask: vi.fn(),
        }),
      );
      expect(host.querySelector('[data-task="t-run-live"] [data-task-meta]')?.textContent).toContain("5s");

      act(() => {
        vi.advanceTimersByTime(3000);
      });
      expect(host.querySelector('[data-task="t-run-live"] [data-task-meta]')?.textContent).toContain("8s");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("BotOverviewTasks list states (UX-STATE-01)", () => {
  it("shows a loading skeleton while cards load instead of the empty state", () => {
    setWebLocaleForTest("en");
    const host = render(createElement(BotOverviewTasks, { tasks: [], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "loading" }));
    const loading = host.querySelector('[data-tasks-loading][role="status"]');
    expect(loading?.getAttribute("aria-label")).toBe("Loading tasks");
    expect(host.querySelector("[data-tasks-empty]")).toBeNull();
  });

  it("says the host is out of reach when offline, and keeps saved tasks visible under an offline note", () => {
    setWebLocaleForTest("en");
    const host = render(createElement(BotOverviewTasks, { tasks: [], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "offline" }));
    expect(host.querySelector("[data-tasks-offline]")?.textContent).toBe("Can't reach your host. Tasks show here when it reconnects.");
    expect(host.querySelector("[data-tasks-empty]")).toBeNull();
    cleanup?.();
    cleanup = null;

    const withTasks = render(createElement(BotOverviewTasks, { tasks: [makeTask("a", { title: "Saved task" })], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "offline" }));
    expect(withTasks.querySelector("[data-tasks-offline]")?.textContent).toBe("Offline · showing saved tasks");
    expect(withTasks.querySelector('[data-task="a"]')).not.toBeNull();
  });

  it("renders a single compact empty row inside the card without verbose prose, and localizes offline state in KO", () => {
    setWebLocaleForTest("en");
    const host = render(createElement(BotOverviewTasks, { tasks: [], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "ready" }));
    expect(host.querySelector("[data-tasks-empty]")?.textContent).toBe("No tasks yet.");
    expect(host.querySelector("[data-tasks-empty-hint]")).toBeNull();
    cleanup?.();
    cleanup = null;
    setWebLocaleForTest("ko");
    const ko = render(createElement(BotOverviewTasks, { tasks: [], now: new Date("2026-12-01T12:00:00Z"), onOpenTask: vi.fn(), listState: "offline" }));
    expect(ko.querySelector("[data-tasks-offline]")?.textContent).toBe("호스트에 연결할 수 없어요. 다시 연결되면 작업이 여기에 표시돼요.");
  });
});

describe("taskListState", () => {
  it("is loading until the first connection settles the cards, offline once it drops, ready when settled", () => {
    expect(taskListState({ connection: "connecting", everConnected: false, fromCache: false, settled: false })).toBe("loading");
    expect(taskListState({ connection: "open", everConnected: true, fromCache: false, settled: false })).toBe("loading");
    expect(taskListState({ connection: "open", everConnected: true, fromCache: false, settled: true })).toBe("ready");
    expect(taskListState({ connection: "closed", everConnected: true, fromCache: false, settled: true })).toBe("offline");
    expect(taskListState({ connection: "connecting", everConnected: true, fromCache: false, settled: true })).toBe("offline");
    expect(taskListState({ connection: "connecting", everConnected: false, fromCache: true, settled: false })).toBe("offline");
    expect(taskListState({ connection: "closed", everConnected: false, fromCache: false, settled: false })).toBe("offline");
  });
});

describe("BotOverviewTasks remote tasks (terra P1)", () => {
  it("opens a remote task by its machine-scoped key and keeps a same-id local task apart", () => {
    setWebLocaleForTest("en");
    const onOpenTask = vi.fn();
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = render(createElement(BotOverviewTasks, {
      tasks: [makeTask("t-same", { title: "Local twin" }), makeTask("t-same", { title: "Remote twin", machine })],
      now: new Date("2026-12-01T12:00:00Z"),
      onOpenTask,
    }));
    const rows = [...host.querySelectorAll<HTMLButtonElement>("[data-task]")];
    expect(rows.map((r) => r.getAttribute("data-task"))).toEqual(["t-same", threadKey("t-same", machine)]);
    act(() => rows[1]!.click());
    act(() => rows[0]!.click());
    expect(onOpenTask.mock.calls).toEqual([[threadKey("t-same", machine)], ["t-same"]]);
  });
});


describe("BotOverviewTasks running spinner (visible-animate-spin)", () => {
  it("spins only while the row is on screen and the window is visible", () => {
    setWebLocaleForTest("en");
    const observers: Array<{ cb: IntersectionObserverCallback; observed: Element[]; self: IntersectionObserver }> = [];
    class FakeIntersectionObserver {
      readonly observed: Element[] = [];
      constructor(cb: IntersectionObserverCallback) {
        observers.push({ cb, observed: this.observed, self: this as unknown as IntersectionObserver });
      }
      observe(el: Element) { this.observed.push(el); }
      unobserve() {}
      disconnect() {}
      takeRecords() { return []; }
    }
    let visibility: DocumentVisibilityState = "visible";
    vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener() {}, removeEventListener() {} }));
    const visibilitySpy = vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    try {
      const host = render(
        createElement(BotOverviewTasks, {
          tasks: [makeTask("t-run", { status: "running", activeRunStartedAt: "2026-12-01T11:59:00Z" })],
          now: new Date("2026-12-01T12:00:00Z"),
          onOpenTask: vi.fn(),
        }),
      );
      const glyph = host.querySelector<HTMLElement>('[data-task-glyph="running"]');
      expect(glyph).not.toBeNull();
      // The always-on [data-spin] animation is gone; the visible-only utility replaces it.
      expect(glyph?.hasAttribute("data-spin")).toBe(false);
      expect(glyph?.classList.contains("goat2-visible-animate-spin")).toBe(true);
      expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("paused");

      const observer = observers.at(-1);
      expect(observer?.observed).toContain(glyph);
      const fire = (isIntersecting: boolean) =>
        observer?.cb([{ target: glyph, isIntersecting } as unknown as IntersectionObserverEntry], observer.self);
      fire(true);
      expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("running");
      fire(false);
      expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("paused");
      fire(true);
      visibility = "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
      expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("paused");
      visibility = "visible";
      document.dispatchEvent(new Event("visibilitychange"));
      expect(glyph?.style.getPropertyValue("--visible-animation-state")).toBe("running");
    } finally {
      cleanup?.();
      cleanup = null;
      visibilitySpy.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("ships its own unscoped spinner rule: v1's utility is scoped to [data-v1] and never reaches the bot home", () => {
    // postcss.config.js runs Tailwind on the lifted files only and wraps v1 rules in :where([data-v1]); the panel is outside any
    // [data-v1] boundary, so the spinner needs a GOAT 2 stylesheet. A real-browser check showed animation-name "none"
    // with the v1 class alone.
    const component = readFileSync(path.resolve(import.meta.dirname, "VisibleSpin.tsx"), "utf8");
    expect(component).toContain('import "./visibleSpin.css";');
    const css = readFileSync(path.resolve(import.meta.dirname, "visibleSpin.css"), "utf8");
    const rule = /\.goat2-visible-animate-spin\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toMatch(/animation:\s*goat2-visible-spin\s[^;]*infinite/);
    expect(rule).toContain("animation-play-state: var(--visible-animation-state, paused)");
    expect(css).toMatch(/@keyframes goat2-visible-spin/);
    expect(css).toMatch(/prefers-reduced-motion: reduce\)\s*\{\s*\.goat2-visible-animate-spin\s*\{\s*animation: none;/);
  });
});

describe("board handoffs", () => {
  it("offers handoffs only on matching local rows and keeps task navigation", () => {
    const open = vi.fn();
    const host = render(createElement(BotOverviewTasks, {
      tasks: [makeTask("local"), makeTask("other"), makeTask("remote", { machine: { nodeId: "p", name: "Peer" } })],
      now: new Date("2026-12-01T12:00:00Z"), onOpenTask: open,
      handoffs: new Map([["local", "m1"], ["remote", "m2"]]),
      botThreadId: "bot", client: {} as never,
    }));
    expect(host.querySelectorAll("[data-task-handoff]")).toHaveLength(1);
    expect(host.querySelector("[data-task-handoff]")?.getAttribute("data-task-handoff")).toBe("local");
    act(() => host.querySelector<HTMLButtonElement>('[data-task="local"]')!.click());
    expect(open).toHaveBeenCalledWith("local");
  });
});
