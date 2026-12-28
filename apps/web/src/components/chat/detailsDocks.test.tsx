// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { item as fakeItem, line as fakeLine } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { LogLine } from "../../host/wire.ts";
import { installForgePort, type ForgePort } from "../../forge/forgePort.ts";
import {
  ThreadAutomationsPanel,
  clearThreadAutomations,
  setThreadAutomations,
} from "./ThreadAutomationsPanel.tsx";
import { ThreadDetailsPrRows } from "./ThreadDetailsPrRows.tsx";
import { ThreadDetailsThreadPrRows, threadShellHasPullRequest } from "./ThreadDetailsThreadPrRows.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
  clearThreadAutomations();
  installForgePort(null);
});

function render(node: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(node);
  });
  return container;
}

const samplePr = (overrides: Partial<PullRequestSummary> = {}): PullRequestSummary => ({
  host: "github.com",
  repository: "org/repo",
  number: 42,
  url: "https://github.com/org/repo/pull/42",
  state: "open",
  title: "Add composer badges",
  headBranch: "feat/badges",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-01T10:00:00.000Z",
  syncedAt: "2026-12-01T10:00:00.000Z",
  ...overrides,
});

describe("ThreadAutomationsPanel", () => {
  it("hides by default when empty (matching GOAT 1) and renders empty state only when hideWhenEmpty={false}", () => {
    const host = render(<ThreadAutomationsPanel threadId="t-empty" />);
    expect(host.querySelector("[data-thread-automations-panel]")).toBeNull();

    act(() => {
      root?.render(<ThreadAutomationsPanel threadId="t-empty" hideWhenEmpty={false} />);
    });
    expect(host.querySelector("[data-thread-automations-panel]")).not.toBeNull();
    expect(host.textContent).toContain("Automations");
    expect(host.textContent).toContain("No automations configured");
  });

  it("renders automations from props or reactive store and triggers toggle and run-now actions", async () => {
    const onToggleEnabled = vi.fn();
    const onRunNow = vi.fn();
    setThreadAutomations("t-auto", [
      {
        id: "auto-1",
        title: "Nightly check",
        cadence: "Every day at 09:00",
        nextRunLabel: "in 3h",
        status: "success",
        enabled: true,
      },
    ]);

    const host = render(
      <ThreadAutomationsPanel
        threadId="t-auto"
        onToggleEnabled={onToggleEnabled}
        onRunNow={onRunNow}
      />,
    );
    expect(host.textContent).toContain("Nightly check");
    expect(host.textContent).toContain("Every day at 09:00 · next in 3h");
    // PHIL-02: a healthy schedule is the default and shows no status badge.
    expect(host.querySelector("[data-automation-status]")).toBeNull();
    expect(host.textContent).not.toContain("Active");

    const runBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Run Nightly check now"]');
    const toggleBtn = host.querySelector<HTMLButtonElement>('button[role="switch"]');
    expect(runBtn).not.toBeNull();
    expect(toggleBtn?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      runBtn?.click();
    });
    expect(onRunNow).toHaveBeenCalledWith("auto-1");

    await act(async () => {
      toggleBtn?.click();
    });
    expect(onToggleEnabled).toHaveBeenCalledWith("auto-1", false);
  });

  it("populates automations automatically from live HostClient schedule.* log lines and reflects updates and deletes", async () => {
    const threadId = "t-live-sched";
    const lines: LogLine[] = [
      fakeLine(1, "2026-12-01T10:00:00.000Z", {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: fakeItem(threadId, "r1", "sched-create-1", "2026-12-01T10:00:00.000Z", {
          type: "dynamic_tool",
          toolName: "mcp__goat__goat_call",
          input: {
            path: "schedule.create",
            args: {
              title: "Build health check",
              prompt: "Check CI status",
              schedule: { type: "interval", everyMs: 300_000 },
            },
          },
          output: {
            status: "ok",
            value: {
              scheduledTaskId: "task-1",
              enabled: true,
              boundThreadId: threadId,
              lastRunStatus: "succeeded",
              nextRunAt: "10:05",
            },
          },
        } as never),
      }),
      fakeLine(2, "2026-12-01T10:01:00.000Z", {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: fakeItem(threadId, "r1", "sched-create-2", "2026-12-01T10:01:00.000Z", {
          type: "dynamic_tool",
          toolName: "goat_call",
          input: {
            path: "schedule.create",
            args: {
              title: "Temporary check",
              schedule: { type: "interval", everyMs: 60_000 },
            },
          },
          output: {
            status: "ok",
            value: { scheduledTaskId: "task-2", enabled: true, boundThreadId: threadId },
          },
        } as never),
      }),
      fakeLine(3, "2026-12-01T10:02:00.000Z", {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: fakeItem(threadId, "r1", "sched-delete-2", "2026-12-01T10:02:00.000Z", {
          type: "dynamic_tool",
          toolName: "goat_call",
          input: { path: "schedule.delete", args: { scheduledTaskId: "task-2" } },
          output: { status: "ok", value: { scheduledTaskId: "task-2", deleted: true } },
        } as never),
      }),
    ];

    const snapshot = {
      connection: "open",
      fromCache: false,
      outbox: [],
      demo: null,
      state: { threads: { [threadId]: { lines } }, cards: {}, bots: {} },
    } as unknown as HostSnapshot;
    const command = vi.fn(async () => ({ ok: true, value: { pausedScheduledTaskIds: ["task-1"] } }));
    const mockClient = {
      subscribe: () => () => {},
      getSnapshot: () => snapshot,
      setDocumentHidden: () => {},
      command,
    } as unknown as HostClient;

    const host = render(
      <HostProvider value={{ client: mockClient, now: () => new Date(), desktop: false, build: null }}>
        <ThreadAutomationsPanel threadId={threadId} />
      </HostProvider>,
    );

    expect(host.querySelector('[data-thread-automation-row="task-1"]')).not.toBeNull();
    expect(host.querySelector('[data-thread-automation-row="task-2"]')).toBeNull();
    expect(host.textContent).toContain("Build health check");
    expect(host.textContent).toContain("Every 5m · next 10:05");
    // A succeeded last run maps to the silent default: no status badge, and never the failed one.
    expect(host.querySelector('[data-thread-automation-row="task-1"] [data-automation-status]')).toBeNull();

    // One click pauses them all, and leaves with the last enabled one.
    const pauseAll = () => host.querySelector<HTMLButtonElement>("[data-thread-automations-pause-all]");
    await act(async () => pauseAll()?.click());
    expect(command.mock.calls).toEqual([[{ type: "pause_thread_automations", threadId }]]);
    expect(host.querySelector('[data-thread-automation-row="task-1"] [data-automation-status]')?.textContent).toBe("Paused");
    expect(pauseAll()).toBeNull();
  });

  it("names only a schedule that deviates from its default, in neutral ink or danger red without a dot or border", () => {
    setThreadAutomations("t-states", [
      { id: "idle", title: "Idle", cadence: "Hourly", status: "idle", enabled: true },
      { id: "ok", title: "Healthy", cadence: "Hourly", status: "success", enabled: true },
      { id: "run", title: "Busy", cadence: "Hourly", status: "running", enabled: true },
      { id: "off", title: "Off", cadence: "Hourly", status: "success", enabled: false },
      { id: "err", title: "Broken", cadence: "Hourly", status: "error", enabled: true },
    ]);
    const host = render(<ThreadAutomationsPanel threadId="t-states" />);
    const status = (id: string) =>
      host.querySelector<HTMLElement>('[data-thread-automation-row="' + id + '"] [data-automation-status]');
    expect(status("idle")).toBeNull();
    expect(status("ok")).toBeNull();
    expect(status("run")?.textContent).toBe("Running");
    expect(status("run")?.className).toContain("text-muted-foreground");
    expect(status("off")?.textContent).toBe("Paused");
    expect(status("off")?.className).toContain("text-muted-foreground");
    expect(status("err")?.className).toContain("text-destructive");
    for (const badge of host.querySelectorAll<HTMLElement>("[data-automation-status]")) {
      expect(badge.className).not.toMatch(/\bborder\b|rounded/);
    }
    expect(host.querySelector("[data-thread-automation-row] .rounded-full")).toBeNull();
  });
});

describe("ThreadDetailsPrRows & ThreadDetailsThreadPrRows", () => {
  it("renders linked PR rows from props, expands multiple PRs, and invokes onOpenPullRequest / onOpen", () => {
    const onOpenPullRequest = vi.fn();
    const host = render(
      <ThreadDetailsPrRows
        pullRequests={[
          samplePr({ number: 42, title: "Primary PR", state: "open" }),
          samplePr({
            number: 43,
            title: "Follow-up PR",
            url: "https://github.com/org/repo/pull/43",
            state: "open",
            isDraft: true,
          }),
        ]}
        onOpenPullRequest={onOpenPullRequest}
      />,
    );

    const primaryRow = host.querySelector<HTMLButtonElement>('[data-thread-details-pr-row="42"]');
    expect(primaryRow).not.toBeNull();
    expect(primaryRow?.textContent).toContain("#42");
    expect(primaryRow?.textContent).toContain("Primary PR");
    expect(primaryRow?.textContent).toContain("Open");

    act(() => {
      primaryRow?.click();
    });
    expect(onOpenPullRequest).toHaveBeenCalledWith(expect.objectContaining({ number: 42 }));

    const showMoreBtn = Array.from(host.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Show 1 more"),
    );
    expect(showMoreBtn).toBeDefined();
    act(() => {
      showMoreBtn?.click();
    });
    const secondaryRow = host.querySelector<HTMLButtonElement>('[data-thread-details-pr-row="43"]');
    expect(secondaryRow).not.toBeNull();
    expect(secondaryRow?.textContent).toContain("Draft");
  });

  it("loads live PR rows via ForgePort when forge is enabled and cwd is provided", async () => {
    const pr = samplePr({ number: 99, title: "Forge loaded PR", state: "merged" });
    const port: ForgePort = {
      isEnabled: () => true,
      subscribe: () => () => {},
      getVersion: () => 1,
      getGitStatus: vi.fn(),
      initGit: async () => { throw new Error("not used"); },
      runGitAction: vi.fn(),
      getThreadPullRequest: vi.fn().mockResolvedValue({ pullRequest: pr }),
      getPullRequest: vi.fn(),
      subscribePullRequest: () => () => {},
    };
    installForgePort(port);

    const onOpen = vi.fn();
    const host = render(
      <ThreadDetailsPrRows
        threadRef={{ environmentId: "env-1" as never, threadId: "t-forge" as never }}
        onOpen={onOpen}
      />,
    );
    await act(async () => {
      await Promise.resolve();
    });

    const row = host.querySelector<HTMLButtonElement>('[data-thread-details-pr-row="99"]');
    expect(row).not.toBeNull();
    expect(row?.textContent).toContain("#99");
    expect(row?.textContent).toContain("Forge loaded PR");
    expect(row?.textContent).toContain("Merged");
    act(() => {
      row?.click();
    });
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("detects PR metadata in threadShellHasPullRequest and renders ThreadDetailsThreadPrRows", () => {
    expect(threadShellHasPullRequest(null)).toBe(false);
    const emptyShell = {
      pullRequests: [],
      linkedPullRequest: null,
      branchPullRequest: null,
    } as unknown as EnvironmentThreadShell;
    expect(threadShellHasPullRequest(emptyShell)).toBe(false);

    const linkedShell = {
      pullRequests: [],
      linkedPullRequest: {
        number: 77,
        url: "https://github.com/org/repo/pull/77",
        repository: "org/repo",
      },
      branchPullRequest: null,
    } as unknown as EnvironmentThreadShell;
    expect(threadShellHasPullRequest(linkedShell)).toBe(true);

    const onOpenLink = vi.fn();
    const host = render(
      <ThreadDetailsThreadPrRows thread={linkedShell} onOpenLink={onOpenLink} />,
    );
    const row = host.querySelector<HTMLButtonElement>('[data-thread-details-pr-row="77"]');
    expect(row).not.toBeNull();
    act(() => {
      row?.click();
    });
    expect(onOpenLink).toHaveBeenCalledWith(expect.anything(), "https://github.com/org/repo/pull/77");
  });
});
