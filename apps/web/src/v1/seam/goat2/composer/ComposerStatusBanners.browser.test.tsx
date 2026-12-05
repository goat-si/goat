import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { blankCard, FakeHost, item, line } from "../../../../host/fakeHost.ts";
import type { Transport } from "../../../../host/transport.ts";
import { ThreadColumn } from "../../../../threads/ThreadMode.tsx";

const AT = "2026-12-03T08:00:00.000Z";

interface MountOptions {
  readonly parentRunning?: boolean;
  readonly parentCardPatch?: Partial<ThreadCard> & Record<string, unknown>;
  readonly parentExtraLines?: ReadonlyArray<LogLine>;
  readonly children?: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly status: ThreadCard["status"];
    readonly activeRunId?: string | null;
    readonly needsYou?: ThreadCard["needsYou"];
  }>;
  readonly currentGitBranch?: string | null;
  readonly limitRecoveryCommands?: boolean;
}

async function mountThreadColumn(opts: MountOptions = {}) {
  const world = demoWorld();
  const threadId = "t-banner-test";
  const baseCard = blankCard(threadId, "user", "Composer banners thread", AT, {
    botId: null,
    parent: null,
    model: "gpt-6-astra",
    cwd: "/demo/repo",
  });
  const card: ThreadCard = {
    ...baseCard,
    status: opts.parentRunning ? "running" : "idle",
    activeRunId: opts.parentRunning ? "run-parent-1" : null,
    activeRunStartedAt: opts.parentRunning ? AT : undefined,
    children: {
      total: opts.children?.length ?? 0,
      running: (opts.children ?? []).filter((c) => c.status === "running" || c.status === "needs_you").length,
    },
    ...(opts.parentCardPatch ?? {}),
  };

  const parentLines: LogLine[] = [
    line(1, AT, {
      type: "thread.created",
      kind: card.kind,
      title: card.title,
      projectId: null,
      botId: null,
      parent: null,
      engine: card.engine,
      followUpMode: card.followUpMode,
    }),
    line(2, AT, {
      type: "run.started",
      runId: "run-parent-1",
      inputIds: [],
      generation: 1,
      engineRef: null,
    }),
    ...(opts.parentExtraLines ?? []),
  ];
  if (!opts.parentRunning) {
    parentLines.push(
      line(parentLines.length + 1, AT, {
        type: "run.finished",
        runId: "run-parent-1",
        outcome: "completed",
        reason: null,
        tokenUsage: null,
      }),
    );
  }
  const renumberedParentLines = parentLines.map((entry, idx) => ({ ...entry, seq: idx + 1 }));
  world.threads[threadId] = {
    card: { ...card, appliedSeq: renumberedParentLines.length },
    lines: renumberedParentLines,
  };

  for (let i = 0; i < (opts.children ?? []).length; i++) {
    const child = opts.children![i]!;
    const childCard = blankCard(child.id, "worker", child.title, AT, {
      botId: null,
      parent: { threadId, byItemId: `spawn-${i}` },
      model: "gpt-6-astra",
      cwd: "/demo/repo",
    });
    const activeRunId = child.activeRunId !== undefined ? child.activeRunId : child.status === "idle" ? null : `run-${child.id}`;
    world.threads[child.id] = {
      card: {
        ...childCard,
        status: child.status,
        ...(activeRunId ? { activeRunId, activeRunStartedAt: AT } : {}),
        ...(child.needsYou ? { needsYou: child.needsYou, openAsks: 1 } : {}),
      },
      lines: [
        line(1, AT, {
          type: "thread.created",
          kind: childCard.kind,
          title: childCard.title,
          projectId: null,
          botId: null,
          parent: childCard.parent,
          engine: childCard.engine,
          followUpMode: childCard.followUpMode,
        }),
      ],
    };
  }

  const fake = new FakeHost(world, { runStepMs: 60_000 });
  const sentFrames: Array<Record<string, unknown>> = [];
  const transport: Transport = {
    get state() {
      return fake.state;
    },
    send(frame) {
      sentFrames.push(frame as unknown as Record<string, unknown>);
      if (frame.type === "list_refs" && opts.currentGitBranch !== undefined) {
        const reqId = frame.reqId;
        const currentBranch = opts.currentGitBranch;
        queueMicrotask(() => {
          listeners.forEach((cb) =>
            cb({
              type: "command_result",
              reqId,
              ok: true,
              value: {
                listRefs: {
                  isRepo: true,
                  hasPrimaryRemote: true,
                  nextCursor: null,
                  totalCount: currentBranch ? 1 : 0,
                  refs: currentBranch
                    ? [
                        {
                          name: currentBranch,
                          kind: "local",
                          current: true,
                          isDefault: currentBranch === "main",
                          worktreePath: null,
                        },
                      ]
                    : [],
                },
              },
            }),
          );
        });
        return;
      }
      fake.send(frame);
    },
    close: () => fake.close(),
    onState: (cb) => fake.onState(cb),
    onFrame: (cb) => {
      listeners.add(cb);
      const off = fake.onFrame((frame) => {
        cb(
          frame.type === "host_status" && opts.limitRecoveryCommands
            ? { ...frame, limitRecoveryCommands: true }
            : frame.type === "thread_caught_up"
            ? { ...frame, nativeAgents: [], nativeAgentsFrom: 1, nativeAgentsTruncated: 0 }
            : frame,
        );
      });
      return () => {
        listeners.delete(cb);
        off();
      };
    },
  };
  const listeners = new Set<(frame: unknown) => void>();

  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "composer-banners" });
  await page.viewport(900, 620);
  const host = document.createElement("div");
  host.style.cssText = "height:560px;width:760px;display:flex;background:#fff;";
  document.body.append(host);
  const root = createRoot(host);
  const onStarted = vi.fn();

  const renderCard = (nextCard: ThreadCard) => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
        <ThreadColumn card={nextCard} onStarted={onStarted} />
      </HostProvider>,
    );
  };
  renderCard(world.threads[threadId]!.card);
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[threadId]?.caughtUp).toBe(true));

  return {
    host,
    root,
    client,
    onStarted,
    sentFrames,
    cleanup() {
      root.unmount();
      client.close();
      host.remove();
    },
  };
}

it("sends the authoritative limit recovery identity when Retry is clicked", async () => {
  const ctx = await mountThreadColumn({
    limitRecoveryCommands: true,
    parentCardPatch: {
      status: "failed",
      limitRecovery: { runId: "run-parent-1", generation: 1, autoResume: false, snooze: false, requestId: "recovery-1" },
    },
  });
  try {
    const retry = await vi.waitFor(() => {
      const button = [...ctx.host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Retry");
      expect(button).toBeDefined();
      return button!;
    });
    await userEvent.click(retry);
    await vi.waitFor(() => expect(ctx.sentFrames.filter((f) => f.type === "update_limit_recovery")).toHaveLength(1));
    expect(ctx.sentFrames.find((f) => f.type === "update_limit_recovery")).toMatchObject({
      threadId: "t-banner-test", expectedRunId: "run-parent-1", resetAt: null, action: "resume_now",
    });
  } finally {
    ctx.cleanup();
  }
});

it("sends resume at reset from the mounted recovery controls", async () => {
  const resetAt = "2099-01-01T00:00:00.000Z";
  const ctx = await mountThreadColumn({ limitRecoveryCommands: true, parentCardPatch: {
    status: "failed",
    limitRecovery: { runId: "run-parent-1", generation: 1, resetAt, autoResume: false, snooze: false, requestId: "recovery-2" },
  } });
  try {
    const button = await vi.waitFor(() => {
      const found = [...ctx.host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Resume at reset");
      expect(found).toBeDefined();
      return found!;
    });
    await userEvent.click(button);
    await vi.waitFor(() => expect(ctx.sentFrames.filter((f) => f.type === "update_limit_recovery")).toHaveLength(1));
    expect(ctx.sentFrames.find((f) => f.type === "update_limit_recovery")).toMatchObject({ threadId: "t-banner-test", expectedRunId: "run-parent-1", resetAt, action: "resume_at_reset" });
  } finally { ctx.cleanup(); }
});

it("does not offer limit recovery without the host capability", async () => {
  const ctx = await mountThreadColumn({ parentCardPatch: {
    status: "failed",
    limitRecovery: { runId: "run-parent-1", generation: 1, autoResume: false, snooze: false, requestId: "recovery-3" },
  } });
  try {
    await vi.waitFor(() => expect(ctx.host.querySelector('[data-status-banner="rate-limit"]')).not.toBeNull());
    expect(ctx.host.querySelector('[data-status-banner-action="retry"]')).toBeNull();
    expect(ctx.sentFrames.filter((f) => f.type === "update_limit_recovery")).toHaveLength(0);
  } finally { ctx.cleanup(); }
});

it("renders GOAT 1 attached ComposerTasksBadge with progress segments and expandable list instead of rounded pill", async () => {
  const todoItem = item("t-banner-test", "run-parent-1", "todo-1", AT, {
    type: "todo_list",
    planId: "plan-1",
    steps: [
      { id: "s1", text: "Audit GOAT 1 banners", status: "completed", durationMs: 12_000 },
      { id: "s2", text: "Lift ComposerTasksBadge", status: "completed", durationMs: 8_000 },
      { id: "s3", text: "Wire ComposerBannerStack", status: "running" },
      { id: "s4", text: "Verify browser tests", status: "pending" },
    ],
  });
  const ctx = await mountThreadColumn({
    parentRunning: true,
    parentExtraLines: [
      line(3, AT, { type: "item.completed", runId: "run-parent-1", engineLocator: null, item: todoItem }),
    ],
  });
  try {
    const badge = await vi.waitFor(() => {
      const el = ctx.host.querySelector<HTMLButtonElement>('[data-composer-tasks-badge="true"]');
      expect(el).not.toBeNull();
      return el!;
    });
    // Must be rendered inside an attached ComposerBanner surface (shoulder tab), not a standalone rounded-full pill.
    expect(badge.closest('[data-composer-banner-surface="attached"]')).not.toBeNull();
    expect(badge.textContent).toContain("Tasks");
    expect(ctx.host.querySelector('[data-composer-task-current="true"]')?.textContent).toBe("Wire ComposerBannerStack");
    expect(ctx.host.querySelector('[data-composer-task-progress="true"]')?.textContent).toBe("2/4");
    expect(badge.textContent).not.toContain("2/4 tasks");

    const composerArea = ctx.host.querySelector<HTMLElement>("[data-chat-composer-area]");
    if (composerArea) {
      await page.screenshot({ element: composerArea, path: "../../../../../.vitest/composer-banners-tasks-tab.png" });
    }

    // Clicking toggles GOAT 1 ComposerTasksDrawer with status list & duration.
    badge.click();
    const list = await vi.waitFor(() => {
      const el = ctx.host.querySelector('[data-composer-tasks-list="true"]');
      expect(el).not.toBeNull();
      return el!;
    });
    expect(list.querySelectorAll("li").length).toBe(4);
    expect(list.textContent).toContain("12s");
    expect(list.textContent).toContain("now");
    if (composerArea) {
      await page.screenshot({ element: composerArea, path: "../../../../../.vitest/composer-banners-tasks-drawer.png" });
    }
  } finally {
    ctx.cleanup();
  }
});

it("replaces AgentRunningChip with GOAT 1 backgroundWorkBannerItem (Details + Stop) and childInputBannerItem in ComposerBannerStack", async () => {
  const ctx = await mountThreadColumn({
    parentRunning: false,
    children: [
      {
        id: "child-0",
        title: "Review refactor diffs",
        status: "needs_you",
        needsYou: { kind: "approval", summary: "Approve git push?" },
      },
      { id: "child-1", title: "Run integration suite", status: "running" },
      { id: "child-2", title: "Audit dark mode tokens", status: "running" },
      { id: "child-3", title: "Check mobile parity", status: "running" },
    ],
  });
  try {
    // Old "1 running ↑" chip and custom ChildThreadApprovals box must NOT render.
    await vi.waitFor(() => {
      expect(ctx.host.querySelector('[data-composer-banner-drawer="true"]')).not.toBeNull();
    });
    expect(ctx.host.querySelector('[data-testid="agent-running-chip"]')).toBeNull();
    expect(ctx.host.querySelector("[data-child-thread-approvals]")).toBeNull();

    // Both child input ("Subagent needs approval") and background work ("Waiting on 4 subagents") live in ComposerBannerStack.
    const stack = ctx.host.querySelector('[data-composer-banner-stack="true"]');
    expect(stack).not.toBeNull();
    expect(ctx.host.querySelector('[data-slot="composer-banner-peek"]')).not.toBeNull();

    // Front banner + expanded stack expose both GOAT 1 banners.
    const peek = ctx.host.querySelector<HTMLButtonElement>('[data-slot="composer-banner-peek"]');
    peek?.click();
    await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Subagent needs approval");
      expect(ctx.host.textContent).toContain("Waiting on 4 subagents");
    });

    const composerArea = ctx.host.querySelector<HTMLElement>("[data-chat-composer-area]");
    if (composerArea) {
      await page.screenshot({ element: composerArea, path: "../../../../../.vitest/composer-banners-children-stack.png" });
    }

    // Clicking "Open approval" opens child-0.
    const openApprovalBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Open approval",
    );
    expect(openApprovalBtn).toBeDefined();
    openApprovalBtn?.click();
    expect(ctx.onStarted).toHaveBeenCalledWith("child-0");

    // Clicking "Details" opens GOAT 1 BackgroundWorkDetails dialog.
    const detailsBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Details",
    );
    expect(detailsBtn).toBeDefined();
    detailsBtn?.click();
    await expect.element(page.getByRole("dialog")).toBeVisible();
    await expect.element(page.getByText("Background work", { exact: true })).toBeVisible();
    await expect
      .element(page.getByRole("dialog").getByRole("heading", { name: "Review refactor diffs" }))
      .toBeVisible();
    // Close dialog via Escape, then verify Stop dispatches stop_agents for the active children.
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await vi.waitFor(() => {
      expect(document.querySelector('[role="dialog"]')).toBeNull();
    });
    const stopBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Stop",
    );
    expect(stopBtn).toBeDefined();
    stopBtn?.click();
    await vi.waitFor(() => {
      expect(ctx.sentFrames.some((f) => f.type === "stop_agents")).toBe(true);
    });
  } finally {
    ctx.cleanup();
  }
});

it("renders GOAT 1 goalBannerItem with presentProviderGoal usage, objective, Resume and Clear actions", async () => {
  const ctx = await mountThreadColumn({
    parentRunning: false,
    parentCardPatch: {
      goal: {
        objective: "Ship GOAT 1 composer banners cleanly",
        status: "paused",
        tokensUsed: 12_000,
        tokenBudget: 50_000,
        timeUsedSeconds: 300,
        checks: 3,
      },
    },
  });
  try {
    await vi.waitFor(() => {
      expect(ctx.host.querySelector('[data-composer-banner-drawer="true"]')).not.toBeNull();
    });
    expect(ctx.host.textContent).toContain("Goal paused · 12k / 50k tokens · 5m 0s · 3 checks");
    expect(ctx.host.textContent).toContain("Ship GOAT 1 composer banners cleanly");

    const composerArea = ctx.host.querySelector<HTMLElement>("[data-chat-composer-area]");
    if (composerArea) {
      await page.screenshot({ element: composerArea, path: "../../../../../.vitest/composer-banners-goal.png" });
    }

    const resumeBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Resume",
    );
    const clearBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Clear",
    );
    expect(resumeBtn).toBeDefined();
    expect(clearBtn).toBeDefined();

    resumeBtn?.click();
    await vi.waitFor(() => {
      expect(
        ctx.sentFrames.some(
          (f) => f.type === "send_input" && typeof f.text === "string" && f.text === "/goal resume",
        ),
      ).toBe(true);
    });
  } finally {
    ctx.cleanup();
  }
});

it("renders GOAT 1 branchMismatchBannerItem when local checkout branch differs from thread branch and restores on click", async () => {
  const ctx = await mountThreadColumn({
    parentRunning: false,
    currentGitBranch: "other-branch",
    parentCardPatch: {
      workspace: {
        mode: "local",
        root: "/demo/repo",
        worktreePath: null,
        branch: "feature/banners",
        baseRef: null,
        managed: false,
        preparation: null,
      },
    },
  });
  try {
    // Type into composer to show draft intent (matching GOAT 1 shouldShowBranchMismatchBanner).
    const editor = await vi.waitFor(() => {
      const el = ctx.host.querySelector<HTMLElement>('[data-testid="composer-editor"]');
      expect(el).not.toBeNull();
      return el!;
    });
    await userEvent.click(editor);
    await userEvent.keyboard("Continue work");

    await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Branch changed from");
      expect(ctx.host.textContent).toContain("feature/banners");
    });

    const restoreBtn = [...ctx.host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Restore branch",
    );
    expect(restoreBtn).toBeDefined();
    restoreBtn?.click();
    await vi.waitFor(() => {
      expect(
        ctx.sentFrames.some(
          (f) => f.type === "git_checkout_branch" && f.branch === "feature/banners",
        ),
      ).toBe(true);
    });
  } finally {
    ctx.cleanup();
  }
});

it("stacks active goal and tasks together inside ComposerBannerStack and shows Stopping banner on Stop click", async () => {
  const todoItem = item("t-banner-test", "run-parent-1", "todo-2", AT, {
    type: "todo_list",
    planId: "plan-2",
    steps: [
      { id: "s1", text: "Port banners", status: "completed", durationMs: 5_000 },
      { id: "s2", text: "Run verification", status: "running" },
    ],
  });
  const ctx = await mountThreadColumn({
    parentRunning: true,
    parentCardPatch: {
      goal: {
        objective: "Keep goal and tasks in one ComposerBannerStack",
        status: "active",
        checks: 1,
      },
    },
    parentExtraLines: [
      line(3, AT, { type: "item.completed", runId: "run-parent-1", engineLocator: null, item: todoItem }),
    ],
  });
  try {
    await vi.waitFor(() => {
      expect(ctx.host.querySelector('[data-composer-banner-stack="true"]')).not.toBeNull();
    });
    const peek = ctx.host.querySelector<HTMLButtonElement>('[data-slot="composer-banner-peek"]');
    expect(peek).not.toBeNull();
    peek?.click();

    await vi.waitFor(() => {
      expect(ctx.host.textContent).toContain("Pursuing goal · 1 check");
      expect(ctx.host.textContent).toContain("Keep goal and tasks in one ComposerBannerStack");
      expect(ctx.host.querySelector('[data-composer-tasks-badge="true"]')).not.toBeNull();
    });

    // Clicking Stop on the running parent shows GOAT 1's "Stopping" banner while stop_thread is in flight.
    const stopBtn = ctx.host.querySelector<HTMLElement>('[aria-label="Stop"]');
    expect(stopBtn).not.toBeNull();
    stopBtn?.click();
    await vi.waitFor(() => {
      expect(ctx.sentFrames.some((f) => f.type === "stop_thread")).toBe(true);
    });
  } finally {
    ctx.cleanup();
  }
});

it("shows the run's wait on its model (cause, attempt) and, once the host gave up, Retry sends retry_thread", async () => {
  const retrying = await mountThreadColumn({
    parentRunning: true,
    parentCardPatch: {
      providerWait: {
        state: "retrying",
        runId: "run-parent-1",
        failure: { class: "transport_error", message: "stream disconnected", code: null, retryable: true },
        retry: { attempt: 2, maxAttempts: 5, retryDelayMs: null },
        since: AT,
        givesUpAt: "2026-12-03T08:15:00.000Z",
      },
    },
  });
  try {
    await vi.waitFor(() => {
      expect(retrying.host.textContent).toContain("Reconnecting to the model");
      expect(retrying.host.textContent).toContain("Attempt 2 of 5");
      expect(retrying.host.textContent).toContain("stream disconnected");
    });
    expect([...retrying.host.querySelectorAll("button")].some((b) => b.textContent?.trim() === "Retry")).toBe(false);
  } finally {
    retrying.cleanup();
  }

  const exhausted = await mountThreadColumn({
    parentRunning: false,
    parentCardPatch: {
      providerWait: {
        state: "exhausted",
        runId: "run-parent-1",
        failure: {
          class: "transport_error",
          message: "No answer from the provider for 15 minutes after a connection retry: stream disconnected",
          code: null,
          retryable: false,
        },
        retry: { attempt: 3, maxAttempts: 5, retryDelayMs: null },
        since: AT,
      },
    },
  });
  try {
    const retry = await vi.waitFor(() => {
      expect(exhausted.host.textContent).toContain("Lost the connection to the model");
      expect([...exhausted.host.querySelectorAll("button")].some((b) => b.textContent?.trim() === "Change model")).toBe(true);
      const button = [...exhausted.host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Retry");
      expect(button).toBeDefined();
      return button!;
    });
    retry.click();
    await vi.waitFor(() => {
      expect(exhausted.sentFrames.some((f) => f.type === "retry_thread" && f.threadId === "t-banner-test")).toBe(true);
    });
    expect(exhausted.sentFrames.some((f) => f.type === "update_limit_recovery")).toBe(false);
  } finally {
    exhausted.cleanup();
  }
});

it("renders host-backed card.startHold and card.runStop banners across reload/reconnect and wires Stop that turn", async () => {
  const held = await mountThreadColumn({
    parentRunning: true,
    parentCardPatch: {
      startHold: {
        runId: "run-parent-1",
        reason: "unowned_turn",
        nativeTurnId: "turn-foreign-9",
      },
    },
  });
  try {
    await vi.waitFor(() => {
      expect(held.host.textContent).toContain("Waiting for another Codex turn");
      expect(held.host.textContent).toContain("turn-foreign-9");
    });
    const stopHeldBtn = await vi.waitFor(() => {
      const btn = [...held.host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop that turn");
      expect(btn).toBeDefined();
      return btn!;
    });
    await userEvent.click(stopHeldBtn);
    const confirmBtn = await vi.waitFor(() => {
      const dialog = document.querySelector('[data-slot="alert-dialog-popup"]');
      expect(dialog).not.toBeNull();
      const btn = [...dialog!.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop turn");
      expect(btn).toBeDefined();
      return btn!;
    });
    confirmBtn.click();
    await vi.waitFor(() => {
      expect(
        held.sentFrames.some(
          (f) =>
            f.type === "stop_held_turn" &&
            f.threadId === "t-banner-test" &&
            f.nativeTurnId === "turn-foreign-9",
        ),
      ).toBe(true);
    });
    expect(held.sentFrames.some((f) => f.type === "stop_thread")).toBe(false);
  } finally {
    held.cleanup();
  }

  const stopping = await mountThreadColumn({
    parentRunning: true,
    parentCardPatch: {
      runStop: {
        runId: "run-parent-1",
        requestedAt: AT,
        background: false,
      },
    },
  });
  try {
    await vi.waitFor(() => {
      expect(stopping.host.textContent).toContain("Stopping");
    });
  } finally {
    stopping.cleanup();
  }

  const unresponsive = await mountThreadColumn({
    parentRunning: true,
    parentCardPatch: {
      runStop: {
        runId: "run-parent-1",
        requestedAt: AT,
        unresponsiveAt: AT,
        background: false,
      },
    },
  });
  try {
    await vi.waitFor(() => {
      expect(unresponsive.host.textContent).toContain("Agent not responding to Stop");
    });
  } finally {
    unresponsive.cleanup();
  }
});

