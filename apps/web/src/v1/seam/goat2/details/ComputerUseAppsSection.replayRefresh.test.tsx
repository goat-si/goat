// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { CommandBody, CommandResult } from "../../../../host/wire.ts";
import { ComputerUseAppsSection } from "./ComputerUseAppsSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function appsResult(threadId: string, apps: ReadonlyArray<string>, reqId = "r"): CommandResult {
  return {
    type: "command_result",
    reqId,
    ok: true,
    value: { computerUseApps: { threadId, apps: apps.map((app) => ({ app })) } },
  };
}

function makeObservedClient(getSnapshot: () => unknown) {
  const listeners = new Set<() => void>();
  const command = vi.fn<(body: CommandBody, clientRequestId?: string) => Promise<CommandResult>>();
  const client = {
    command,
    watchComputerUseAppsCapability: vi.fn((cb: (enabled: boolean | null) => void) => {
      cb(true);
      return () => {};
    }),
    subscribe: (cb: () => void) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getSnapshot,
    setDocumentHidden: () => {},
  } as unknown as HostClient;
  const emit = () => {
    listeners.forEach((cb) => cb());
  };
  return { client, command, emit };
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function renderSection(client: HostClient, threadId = "t"): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(ComputerUseAppsSection, { threadId }),
      }),
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

describe("ComputerUseAppsSection approval replay refresh scoping", () => {
  it("ignores unrelated approval resolutions in partial history when open records are present, and refreshes for known CUA grants and revokes", async () => {
    let lines: Array<Record<string, unknown>> = [
      {
        seq: 10,
        type: "checkpoint",
        fold: {
          openRequests: [
            { requestId: "req-shell-pre", runId: "run-1", itemId: null, kind: "approval", summary: "Run cargo test?" },
            {
              requestId: "req-cua-pre",
              runId: "run-1",
              itemId: null,
              kind: "approval",
              summary: "Control Safari?",
              computerUseApp: { app: "Safari" },
            },
          ],
        },
      },
    ];
    const { client, command, emit } = makeObservedClient(() => ({
      outbox: [],
      state: { threads: { t: { caughtUp: true, hasOlder: true, lines } } },
    }));
    command
      .mockResolvedValueOnce(appsResult("t", ["Notes"], "r-init"))
      .mockResolvedValueOnce(appsResult("t", ["Notes", "Safari"], "r-cua-pre"))
      .mockResolvedValueOnce(appsResult("t", ["Notes", "Safari", "Calendar"], "r-cua-item"))
      .mockResolvedValueOnce(appsResult("t", ["Notes", "Calendar"], "r-cua-revoke"));

    const container = renderSection(client);
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Notes");

    // Pre-checkpoint non-CUA approval resolves -> open record is in checkpoint fold, must NOT refresh.
    lines = [...lines, { seq: 11, type: "request.resolved", requestId: "req-shell-pre", outcome: "acceptForSession" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);

    // Live non-CUA approvals open and resolve with acceptAlways / withdrawn -> known non-CUA, must NOT refresh.
    lines = [
      ...lines,
      { seq: 12, type: "request.opened", requestId: "req-shell-live", runId: "run-2", itemId: null, kind: "approval", summary: "Edit file?" },
      { seq: 13, type: "request.resolved", requestId: "req-shell-live", outcome: "acceptAlways" },
      { seq: 14, type: "request.opened", requestId: "req-other-withdrawn", runId: "run-2", itemId: null, kind: "approval", summary: "Run script?" },
      { seq: 15, type: "request.resolved", requestId: "req-other-withdrawn", outcome: "withdrawn" },
    ];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);

    // Pre-checkpoint CUA approval resolves -> known CUA open record in checkpoint fold, MUST refresh.
    lines = [...lines, { seq: 16, type: "request.resolved", requestId: "req-cua-pre", outcome: "acceptForSession" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Safari");

    // Live CUA approval identified via its CUA item resolves -> known CUA, MUST refresh.
    lines = [
      ...lines,
      {
        seq: 17,
        type: "request.opened",
        requestId: "req-cua-item",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Run screen cell?",
        item: { id: "c1", type: "screen_cell" },
      },
      { seq: 18, type: "request.resolved", requestId: "req-cua-item", outcome: "acceptForSession" },
    ];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(3);
    expect(container.textContent).toContain("Calendar");

    // Live CUA revoke audit record opens and resolves withdrawn -> known CUA, MUST refresh.
    lines = [
      ...lines,
      {
        seq: 19,
        type: "request.opened",
        requestId: "req-cua-revoke",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Always allow revoked: Safari",
        computerUseApp: { app: "Safari" },
      },
      { seq: 20, type: "request.resolved", requestId: "req-cua-revoke", outcome: "withdrawn" },
    ];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).not.toContain("Safari");
  });

  it("uses the partial-history fallback refresh only when the matching open record is missing, and respects checkpointFold openRequests", async () => {
    let checkpointFold: Record<string, unknown> | null = {
      openRequests: [
        { requestId: "req-fold-shell", runId: "run-1", itemId: null, kind: "approval", summary: "Run build?" },
        {
          requestId: "req-fold-cua",
          runId: "run-1",
          itemId: null,
          kind: "approval",
          summary: "Control Calendar?",
          computerUseApp: { app: "Calendar" },
        },
      ],
    };
    let lines: Array<Record<string, unknown>> = [{ seq: 10, type: "run.started", runId: "run-1" }];
    const { client, command, emit } = makeObservedClient(() => ({
      outbox: [],
      state: { threads: { t: { caughtUp: true, hasOlder: true, checkpointFold, lines } } },
    }));
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-init"))
      .mockResolvedValueOnce(appsResult("t", ["Calendar"], "r-fold-cua"))
      .mockResolvedValueOnce(appsResult("t", ["Calendar", "Notes"], "r-fallback"));

    const container = renderSection(client);
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);

    // Non-CUA open record present in view.checkpointFold -> must NOT refresh.
    lines = [...lines, { seq: 11, type: "request.resolved", requestId: "req-fold-shell", outcome: "acceptAlways" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);

    // Non-grant outcomes with missing open records -> must NOT refresh.
    lines = [
      ...lines,
      { seq: 12, type: "request.resolved", requestId: "req-missing-once", outcome: "accept" },
      { seq: 13, type: "request.resolved", requestId: "req-missing-decline", outcome: "decline" },
    ];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);

    // CUA open record present in view.checkpointFold -> MUST refresh.
    lines = [...lines, { seq: 14, type: "request.resolved", requestId: "req-fold-cua", outcome: "acceptForSession" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Calendar");

    // Standing-grant resolution whose matching open record is missing -> fallback MUST refresh.
    checkpointFold = { openRequests: [] };
    lines = [...lines, { seq: 15, type: "request.resolved", requestId: "req-missing-open", outcome: "acceptForSession" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(3);
    expect(container.textContent).toContain("Notes");
  });

  it("handles a sequence gap as partial history: skips known non-CUA approvals and falls back when the open record is missing", async () => {
    let lines: Array<Record<string, unknown>> = [
      { seq: 1, type: "thread.created" },
      { seq: 5, type: "request.opened", requestId: "req-shell-gap", runId: "run-1", itemId: null, kind: "approval", summary: "Run tests?" },
    ];
    const { client, command, emit } = makeObservedClient(() => ({
      outbox: [],
      state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } },
    }));
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-init"))
      .mockResolvedValueOnce(appsResult("t", ["Notes"], "r-gap-fallback"));

    const container = renderSection(client);
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);

    // Known non-CUA approval resolves across a sequence gap -> must NOT refresh.
    lines = [...lines, { seq: 6, type: "request.resolved", requestId: "req-shell-gap", outcome: "acceptAlways" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);

    // Resolution whose open record fell inside the seq 2..4 gap -> fallback MUST refresh.
    lines = [...lines, { seq: 7, type: "request.resolved", requestId: "req-from-gap", outcome: "acceptForSession" }];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Notes");
  });

  it("does not refresh on unrelated or orphan resolutions in complete contiguous history", async () => {
    let lines: Array<Record<string, unknown>> = [
      { seq: 1, type: "item.completed", item: { id: "c1", type: "screen_cell" } },
      { seq: 2, type: "request.opened", requestId: "req-shell", runId: "run-1", itemId: null, kind: "approval", summary: "Run build?" },
    ];
    const { client, command, emit } = makeObservedClient(() => ({
      outbox: [],
      state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } },
    }));
    command.mockResolvedValueOnce(appsResult("t", ["Notes"], "r-init"));

    renderSection(client);
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);

    lines = [
      ...lines,
      { seq: 3, type: "request.resolved", requestId: "req-shell", outcome: "acceptAlways" },
      { seq: 4, type: "request.resolved", requestId: "req-orphan", outcome: "acceptForSession" },
    ];
    await act(async () => {
      emit();
    });
    expect(command).toHaveBeenCalledTimes(1);
  });
});
