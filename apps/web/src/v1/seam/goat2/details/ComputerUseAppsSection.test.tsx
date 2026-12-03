// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { CommandBody, CommandResult } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { ComputerUseAppsSection } from "./ComputerUseAppsSection.tsx";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function appsResult(threadId: string, apps: ReadonlyArray<string>, reqId = "r"): CommandResult {
  return { type: "command_result", reqId, ok: true, value: { computerUseApps: { threadId, apps: apps.map((app) => ({ app })) } } };
}
function deniedResult(reqId = "r-denied"): CommandResult {
  return { type: "command_result", reqId, ok: false, error: { code: "permission_denied", reason: "denied", message: "Denied", retryable: false } };
}

function makeMockClient(initialCapability: boolean | null) {
  let capability = initialCapability;
  const watchers = new Set<(enabled: boolean | null) => void>();
  const command = vi.fn<(body: CommandBody, clientRequestId?: string) => Promise<CommandResult>>();
  const client = {
    command,
    watchComputerUseAppsCapability: vi.fn((cb: (enabled: boolean | null) => void) => {
      watchers.add(cb);
      cb(capability);
      return () => {
        watchers.delete(cb);
      };
    }),
    setDocumentHidden: () => {},
  } as unknown as HostClient;
  const setCapability = (next: boolean | null) => {
    capability = next;
    for (const cb of watchers) cb(next);
  };
  return { client, command, setCapability };
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function renderWithClient(client: HostClient | null, element: React.ReactElement): { container: HTMLDivElement; root: Root } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const wrap = (node: React.ReactElement) =>
    client
      ? createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: node,
        })
      : node;
  act(() => {
    root.render(wrap(element));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

describe("ComputerUseAppsSection", () => {
  it("skips only proven complete history and waits for this thread's outbox", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let snapshot = { outbox: [] as Array<{ target: { threadId: string }; status: string }>, state: { threads: { t: { caughtUp: true, hasOlder: false, lines: [{ seq: 1, type: "thread.created" }] } } } };
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => snapshot,
    });
    command.mockResolvedValue({ type: "command_result", reqId: "r", ok: true, value: { computerUseApps: { threadId: "t", apps: [] } } });
    renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    act(() => {
      snapshot = { ...snapshot, outbox: [{ target: { threadId: "t" }, status: "sending" }], state: { threads: { t: { ...snapshot.state.threads.t, hasOlder: true } } } };
      listeners.forEach((cb) => cb());
    });
    expect(command).not.toHaveBeenCalled();
    await act(async () => { snapshot = { ...snapshot, outbox: [] }; listeners.forEach((cb) => cb()); });
    expect(command).toHaveBeenCalledTimes(1);
    act(() => { snapshot = { ...snapshot }; listeners.forEach((cb) => cb()); });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("skips complete empty history but reads when computer use starts without a grant", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let running: Record<string, unknown> = {};
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => ({ outbox: [], state: { threads: { t: { caughtUp: true, hasOlder: false, lines: [], running } } } }),
    });
    command.mockResolvedValue({ type: "command_result", reqId: "r", ok: true, value: { computerUseApps: { threadId: "t", apps: [] } } });
    renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    await act(async () => {
      running = { cell: { id: "cell", type: "screen_cell" } };
      listeners.forEach((cb) => cb());
    });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("treats a complete contiguous history with checkpoint lines and no CUA activity as inactive without issuing a read", async () => {
    const { client, command } = makeMockClient(true);
    const snapshot = {
      outbox: [],
      state: {
        threads: {
          t: {
            caughtUp: true,
            hasOlder: false,
            lines: [
              { seq: 1, type: "thread.created" },
              { seq: 2, type: "run.started" },
              { seq: 3, type: "run.finished" },
              { seq: 4, type: "checkpoint" },
            ],
          },
        },
      },
    };
    Object.assign(client, {
      subscribe: () => () => {},
      getSnapshot: () => snapshot,
    });
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("waits for an in-flight thread replay (caughtUp: false) before deciding whether to issue a read", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let snapshot = {
      outbox: [],
      state: {
        threads: {
          t: { caughtUp: false, hasOlder: false, lines: [] as Array<{ seq: number; type: string }> },
        },
      },
    };
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => snapshot,
    });
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    // While replay is in flight, must NOT fire list_computer_use_apps and must NOT show empty copy.
    expect(command).not.toHaveBeenCalled();
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    // Once replay catches up with complete contiguous history (including checkpoint) and no CUA activity:
    await act(async () => {
      snapshot = {
        outbox: [],
        state: {
          threads: {
            t: {
              caughtUp: true,
              hasOlder: false,
              lines: [
                { seq: 1, type: "thread.created" },
                { seq: 2, type: "checkpoint" },
              ],
            },
          },
        },
      };
      listeners.forEach((cb) => cb());
    });
    expect(command).not.toHaveBeenCalled();
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("still reads when replay starts at a checkpoint after seq 1", async () => {
    const { client, command } = makeMockClient(true);
    Object.assign(client, {
      subscribe: () => () => {},
      getSnapshot: () => ({
        outbox: [],
        state: {
          threads: {
            t: {
              caughtUp: true,
              hasOlder: true,
              lines: [{ seq: 10, type: "checkpoint" }],
            },
          },
        },
      }),
    });
    command.mockResolvedValueOnce({
      type: "command_result",
      reqId: "r-cp",
      ok: true,
      value: { computerUseApps: { threadId: "t", apps: [{ app: "Notes" }] } },
    });
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Notes");
  });

  it("models loading -> slow/retrying -> error cleanly across hanging timeouts and dispatches a fresh read on manual Retry", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const { client, command } = makeMockClient(true);
    const hanging = deferred<CommandResult>();
    command
      .mockImplementationOnce(() => hanging.promise)
      .mockImplementationOnce(() => deferred<CommandResult>().promise)
      .mockImplementationOnce(() => deferred<CommandResult>().promise)
      .mockImplementationOnce(() => deferred<CommandResult>().promise);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));

    // (a1) 0-300ms: heading + 32px blank spacer row with aria-busy="true", no text/spinner, no empty copy.
    const spacer = container.querySelector('[aria-busy="true"]');
    expect(spacer).not.toBeNull();
    expect(spacer?.textContent).toBe("");
    expect(container.textContent).not.toContain("No apps");
    expect(container.textContent).not.toContain("Loading allowed apps");

    // (a2) >300ms: muted loading row.
    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[role="status"]')?.textContent).toBe("");

    // Attempt 0 hangs past its 2.5s per-attempt deadline -> retries silently while keeping "Loading allowed apps…" until 5s.
    await act(async () => { await vi.advanceTimersByTimeAsync(2_200); });
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[role="alert"]')).toBeNull();

    // Retry 1 fires at t=3.0s (+500ms), transitions to "Still loading allowed apps…" at t=5.0s;
    // Retry 2 fires at 5.5s (+1s), Retry 3 fires at 9.0s (+2s) -> all 4 attempts run within the 10s budget!
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(command).toHaveBeenCalledTimes(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
    expect(container.textContent).toContain("Still loading allowed apps…");
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(command).toHaveBeenCalledTimes(3);
    await act(async () => { await vi.advanceTimersByTimeAsync(3_500); });
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).toContain("Still loading allowed apps…");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");

    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(command).toHaveBeenCalledTimes(4);

    // (c) Final failure: muted error + neutral Retry button, no empty copy, no revoke controls, one polite status announcement.
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector("ul")).toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
    const status = container.querySelector('[role="status"]');
    expect(status?.getAttribute("aria-live")).toBe("polite");
    expect(status?.textContent).toContain("Couldn't load allowed apps.");

    // Manual Retry immediately issues a NEW command (never reusing the timed-out flight), shows aria-disabled
    // "Trying again…" without layout shift, blocks double click, and moves focus to heading on success.
    const retryDeferred = deferred<CommandResult>();
    command.mockImplementationOnce(() => retryDeferred.promise);
    const retryBtn = container.querySelector<HTMLButtonElement>("button")!;
    expect(retryBtn.querySelector('[data-retry-label]')?.textContent).toBe("Retry");
    act(() => {
      retryBtn.click();
      retryBtn.click();
    });
    expect(command).toHaveBeenCalledTimes(5);
    expect(retryBtn.getAttribute("aria-disabled")).toBe("true");
    expect(retryBtn.querySelector('[data-retry-label]')?.textContent).toBe("Trying again…");

    await act(async () => {
      retryDeferred.resolve(appsResult("t", ["Notes"], "r-ok"));
      await retryDeferred.promise;
    });
    expect(container.textContent).toContain("Notes");
    expect(container.querySelector("h3")?.getAttribute("tabindex")).toBe("-1");
    expect(document.activeElement).toBe(container.querySelector("h3"));
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Loaded allowed apps.");
  });

  it("holds the >300ms loading row for at least 400ms to prevent flicker", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const slow = deferred<CommandResult>();
    command.mockImplementationOnce(() => slow.promise);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-hold" }));

    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    expect(container.textContent).toContain("Loading allowed apps…");

    // Resolves 50ms after loading text appeared; must hold until 400ms elapsed from 300ms (t=700ms).
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });
    await act(async () => {
      slow.resolve(appsResult("t-hold", ["Safari"], "r-hold"));
      await slow.promise;
    });
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("Safari");

    await act(async () => { await vi.advanceTimersByTimeAsync(349); });
    expect(container.textContent).toContain("Loading allowed apps…");

    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(container.textContent).toContain("Safari");
  });

  it("skips silent retries immediately on 4xx or permission errors", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    command.mockResolvedValue({
      type: "command_result",
      reqId: "r-perm",
      ok: false,
      error: { code: "permission_denied", reason: "denied", message: "Permission denied", retryable: false },
    });
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-perm" }));
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(command).toHaveBeenCalledTimes(1);
    // Window focus must not spam retries after a permanent 4xx/permission error.
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("caps silent retries at the 10-second total retry window and retries on window focus for transient errors", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const { client, command } = makeMockClient(true);
    command.mockImplementation(() => deferred<CommandResult>().promise);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-cap" }));

    // Advance straight through the 10s window: reaches final error within 10s with bounded retries.
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).toContain("Couldn't load allowed apps.");

    // Transient error allows focus-triggered recovery (fresh command, never reusing timed-out flight).
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(5);
  });

  it("never shows confirmed-empty copy while retrying or failing after a previous empty read", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let outbox: Array<{ target: { threadId: string }; status: string }> = [];
    const lines = [{ seq: 1, type: "item.completed", item: { id: "c1", type: "screen_cell" } }];
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => ({ outbox, state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } } }),
    });
    const retryDeferred = deferred<CommandResult>();
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-empty-1"))
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-fail-2",
        ok: false,
        error: { code: "permission_denied", reason: "denied", message: "Denied", retryable: false },
      })
      .mockImplementationOnce(() => retryDeferred.promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();

    // Trigger refresh via outbox pending -> idle; refresh fails -> must show error section, NOT confirmed-empty copy.
    outbox = [{ target: { threadId: "t" }, status: "sending" }];
    act(() => { listeners.forEach((cb) => cb()); });
    outbox = [];
    await act(async () => { listeners.forEach((cb) => cb()); });
    expect(container.querySelector("[data-computer-use-apps-section]")).not.toBeNull();
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    expect(container.textContent).not.toContain("No apps are always allowed");

    // Click manual Retry -> while "Trying again…" is visible, confirmed-empty copy must stay hidden.
    const retryBtn = container.querySelector<HTMLButtonElement>("button")!;
    act(() => { retryBtn.click(); });
    expect(retryBtn.querySelector('[data-retry-label]')?.textContent).toBe("Trying again…");
    expect(container.textContent).not.toContain("No apps are always allowed");

    // After manual Retry succeeds with 0 apps, visual section hides while polite status announces empty result.
    await act(async () => {
      retryDeferred.resolve(appsResult("t", [], "r-empty-3"));
      await retryDeferred.promise;
    });
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.querySelector('[role="status"]')?.textContent).toContain("No apps are always allowed in this conversation.");
  });

  it("holds the loading row for at least 400ms across a slow pending replay catching up to inactive", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let snapshot = { outbox: [], state: { threads: { t: { caughtUp: false, hasOlder: false, lines: [] as Array<{ seq: number; type: string }> } } } };
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => snapshot,
    });

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    expect(container.textContent).toContain("Loading allowed apps…");

    // Replay catches up to inactive 10ms later (t=310ms): must keep Loading visible until t=700ms (>=400ms hold).
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    snapshot = { outbox: [], state: { threads: { t: { caughtUp: true, hasOlder: false, lines: [{ seq: 1, type: "thread.created" }, { seq: 2, type: "checkpoint" }] } } } };
    await act(async () => { listeners.forEach((cb) => cb()); });
    expect(command).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps are always allowed");

    await act(async () => { await vi.advanceTimersByTimeAsync(389); });
    expect(container.textContent).toContain("Loading allowed apps…");

    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("keeps the 0-300ms blank spacer during fast transient retries and does not flash Still loading before 300ms", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const { client, command } = makeMockClient(true);
    command.mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(appsResult("t-fast-retry", ["Notes"], "r-ok"));
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-fast-retry" }));
    await act(async () => {});
    expect(container.querySelector('[data-computer-use-apps-loading-spacer]')).not.toBeNull();
    expect(container.textContent).not.toContain("Still loading");
    expect(container.textContent).not.toContain("No apps");

    await act(async () => { await vi.advanceTimersByTimeAsync(299); });
    expect(container.textContent).not.toContain("Still loading");

    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("Still loading");

    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(container.textContent).toContain("Loading allowed apps…");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(container.textContent).toContain("Notes");
  });

  it("does not steal focus when the user moved focus outside the section before manual Retry succeeds", async () => {
    const { client, command } = makeMockClient(true);
    const retryDeferred = deferred<CommandResult>();
    command
      .mockResolvedValueOnce({ type: "command_result", reqId: "r-err", ok: false, error: { code: "permission_denied", reason: "denied", message: "Denied", retryable: false } })
      .mockImplementationOnce(() => retryDeferred.promise);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-focus" }));
    await act(async () => {});

    const outside = document.createElement("input");
    document.body.appendChild(outside);
    const retryBtn = container.querySelector<HTMLButtonElement>("button")!;
    act(() => { retryBtn.click(); });
    outside.focus();
    expect(document.activeElement).toBe(outside);

    await act(async () => {
      retryDeferred.resolve(appsResult("t-focus", [], "r-ok"));
      await retryDeferred.promise;
    });
    expect(document.activeElement).toBe(outside);
    expect(container.textContent).toContain("No apps are always allowed in this conversation.");
  });

  it("shows initial load error rather than refresh error when an inactive thread gains CUA activity and its first read fails", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let lines: Array<Record<string, unknown>> = [{ seq: 1, type: "thread.created" }];
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => ({ outbox: [], state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } } }),
    });
    command.mockResolvedValue(deniedResult("r-fail"));

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();

    // CUA starts on this thread; first real read fails -> must show initial loadError, NOT "Showing the last list we loaded".
    lines = [{ seq: 1, type: "thread.created" }, { seq: 2, type: "item.completed", item: { id: "c1", type: "screen_cell" } }];
    await act(async () => { listeners.forEach((cb) => cb()); });
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    expect(container.textContent).not.toContain("Showing the last list we loaded");
    expect(container.textContent).not.toContain("No apps are always allowed");
  });

  it("keeps last-known apps and renders muted refresh error footer with Retry when refresh fails", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    const lines: Array<Record<string, unknown>> = [{ seq: 1, type: "item.completed", item: { id: "c1", type: "screen_cell" } }];
    let outbox: Array<{ target: { threadId: string }; status: string }> = [];
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => ({ outbox, state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } } }),
    });
    command.mockResolvedValueOnce(appsResult("t", ["Notes"], "r-1")).mockResolvedValue(deniedResult("r-2"));

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(container.textContent).toContain("Notes");

    outbox = [{ target: { threadId: "t" }, status: "sending" }];
    act(() => { listeners.forEach((cb) => cb()); });
    outbox = [];
    await act(async () => { listeners.forEach((cb) => cb()); });

    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Couldn't refresh. Showing the last list we loaded.");
    expect(container.textContent).toContain("Retry");
  });

  it("localizes heading, loading, error, empty hint with real approval label, and revoke controls in Korean", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    setWebLocaleForTest("ko");
    const { client, command } = makeMockClient(true);
    const pending1 = deferred<CommandResult>();
    const pending2 = deferred<CommandResult>();
    command.mockImplementationOnce(() => pending1.promise).mockImplementationOnce(() => pending2.promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-ko" }));
    expect(container.textContent).toContain("이 대화에서 GOAT가 제어할 수 있는 앱");

    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    expect(container.textContent).toContain("허용된 앱을 불러오는 중이에요…");

    // At 5s threshold (with silent retries in flight), transitions to Korean still-loading copy.
    await act(async () => { await vi.advanceTimersByTimeAsync(4_700); });
    expect(container.textContent).toContain("아직 허용된 앱을 불러오는 중이에요…");

    await act(async () => {
      pending2.resolve(appsResult("t-ko", [], "r-ko-empty"));
      await pending2.promise;
    });
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("shares one outstanding read and subsequent retry across two concurrent observers of the same thread", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const { client, command } = makeMockClient(true);
    const firstFlight = deferred<CommandResult>();
    const retryFlight = deferred<CommandResult>();
    command.mockImplementationOnce(() => firstFlight.promise).mockImplementationOnce(() => retryFlight.promise);

    const first = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    const second = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    expect(command).toHaveBeenCalledTimes(1);

    // Transient failure triggers a shared retry at +500ms (must NOT issue overlapping retries).
    await act(async () => { firstFlight.reject(new Error("offline")); });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(command).toHaveBeenCalledTimes(2);

    await act(async () => {
      retryFlight.resolve(appsResult("t", ["Notes"], "r"));
      await retryFlight.promise;
    });
    // Hold >=400ms from 300ms loading text.
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(first.container.textContent).toContain("Notes");
    expect(second.container.textContent).toContain("Notes");
  });

  it("accepts a slow 3-second valid reply from attempt 0 within the 10-second window instead of discarding it", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const { client, command } = makeMockClient(true);
    const slowAttempt0 = deferred<CommandResult>();
    command.mockImplementationOnce(() => slowAttempt0.promise).mockImplementation(() => deferred<CommandResult>().promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-3s" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    expect(container.textContent).toContain("Loading allowed apps…");

    // Attempt 0 exceeds its 2.5s hedge deadline, then delivers a valid reply at t=3.0s.
    await act(async () => { await vi.advanceTimersByTimeAsync(2_700); });
    expect(container.textContent).toContain("Loading allowed apps…");
    await act(async () => {
      slowAttempt0.resolve(appsResult("t-3s", ["Notes"], "r-3s"));
      await slowAttempt0.promise;
    });
    expect(container.textContent).toContain("Notes");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");
  });

  it("refreshes the list when an Always allow approval resolves after request.opened already triggered an empty read", async () => {
    const { client, command } = makeMockClient(true);
    const listeners = new Set<() => void>();
    let lines: Array<Record<string, unknown>> = [
      { seq: 1, type: "thread.created" },
      { seq: 2, type: "request.opened", requestId: "req-cua-1", computerUseApp: { app: "Notes" } },
    ];
    Object.assign(client, {
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      getSnapshot: () => ({ outbox: [], state: { threads: { t: { caughtUp: true, hasOlder: false, lines } } } }),
    });
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-before"))
      .mockResolvedValueOnce(appsResult("t", ["Notes"], "r-after"));

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();

    // User approves Always allow -> request.resolved (acceptForSession) arrives -> must refresh and show Notes + Revoke.
    lines = [
      ...lines,
      { seq: 3, type: "request.resolved", requestId: "req-cua-1", outcome: "acceptForSession" },
      { seq: 4, type: "run.finished", runId: "run-1" },
      { seq: 5, type: "checkpoint" },
    ];
    await act(async () => { listeners.forEach((cb) => cb()); });
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Notes");
    expect(container.querySelector('button[aria-label="Revoke Notes"]')).not.toBeNull();
  });

  it("keeps accepting a valid 9.5s reply under minimum jitter after the last hedge expires, and aborts retries on a late 4xx denial", async () => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { client, command } = makeMockClient(true);
    const attempt0 = deferred<CommandResult>();
    const attempt3 = deferred<CommandResult>();
    command
      .mockImplementationOnce(() => attempt0.promise)
      .mockImplementationOnce(() => deferred<CommandResult>().promise)
      .mockImplementationOnce(() => deferred<CommandResult>().promise)
      .mockImplementationOnce(() => attempt3.promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-min-jitter" }));
    // With minimum jitter (0.4s/0.8s/1.6s), attempt 3 starts at 8.3s; a transient unavailable at 8.4s must NOT
    // discard attempt 0's still-outstanding valid reply arriving at 9.5s.
    await act(async () => { await vi.advanceTimersByTimeAsync(8_400); });
    expect(command).toHaveBeenCalledTimes(4);
    await act(async () => {
      attempt3.resolve({
        type: "command_result",
        reqId: "r-unavail",
        ok: false,
        error: { code: "unavailable", reason: "busy", message: "Busy", retryable: true },
      });
      await attempt3.promise;
    });
    expect(container.textContent).toContain("Still loading allowed apps…");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");

    await act(async () => { await vi.advanceTimersByTimeAsync(1_100); });
    await act(async () => {
      attempt0.resolve(appsResult("t-min-jitter", ["Notes"], "r-95"));
      await attempt0.promise;
    });
    expect(container.textContent).toContain("Notes");

    // Late permission_denied at 2.6s (just after 2.5s hedge) must abort remaining silent retries immediately.
    const lateDenial = deferred<CommandResult>();
    const lateClient = makeMockClient(true);
    lateClient.command.mockImplementationOnce(() => lateDenial.promise).mockImplementation(() => deferred<CommandResult>().promise);
    const lateView = renderWithClient(lateClient.client, createElement(ComputerUseAppsSection, { threadId: "t-late-4xx" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(2_600); });
    expect(lateClient.command).toHaveBeenCalledTimes(1);
    await act(async () => {
      lateDenial.resolve({
        type: "command_result",
        reqId: "r-denied",
        ok: false,
        error: { code: "permission_denied", reason: "denied", message: "Denied", retryable: false },
      });
      await lateDenial.promise;
    });
    expect(lateView.container.textContent).toContain("Couldn't load allowed apps.");
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(lateClient.command).toHaveBeenCalledTimes(1);
  });

  it("hides cleanly and sends zero commands when host_status.computerUseApps is false or client is absent", async () => {
    const noClient = renderWithClient(null, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    expect(noClient.container.textContent).toBe("");

    const { client, command } = makeMockClient(false);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});
    expect(container.textContent).toBe("");
    expect(command).not.toHaveBeenCalled();
  });

  it("loads approved apps via list_computer_use_apps and hides the section when none are granted", async () => {
    const { client, command } = makeMockClient(true);
    command.mockResolvedValueOnce(appsResult("t-empty", [], "r-empty"));

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-empty" }));
    await act(async () => {});

    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "list_computer_use_apps", threadId: "t-empty" });
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("revokes an app with exact {threadId, app}, guards double-clicks while in-flight, and updates from payload", async () => {
    const { client, command } = makeMockClient(true);
    const revokeDeferred = deferred<CommandResult>();
    command.mockResolvedValueOnce(appsResult("t-1", ["Notes", "Safari"], "r-list")).mockImplementationOnce(() => revokeDeferred.promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});

    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Safari");

    const notesRevoke = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]');
    const safariRevoke = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Safari"]');
    expect(notesRevoke).not.toBeNull();
    expect(safariRevoke).not.toBeNull();

    act(() => {
      notesRevoke!.click();
      notesRevoke!.click();
    });

    expect(command).toHaveBeenCalledTimes(2);
    expect(command).toHaveBeenNthCalledWith(2, { type: "revoke_computer_use_app", threadId: "t-1", app: "Notes" });
    expect(notesRevoke!.disabled).toBe(true);
    expect(safariRevoke!.disabled).toBe(true);
    expect(notesRevoke!.textContent).toContain("Revoking");

    await act(async () => {
      revokeDeferred.resolve(appsResult("t-1", ["Safari"], "r-revoke"));
      await revokeDeferred.promise;
    });

    expect(container.textContent).not.toContain("Notes");
    expect(container.textContent).toContain("Safari");
    const remainingRevoke = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Safari"]');
    expect(remainingRevoke?.disabled).toBe(false);
  });

  it("shows an accessible error and keeps the app listed when revoke fails", async () => {
    const { client, command } = makeMockClient(true);
    command
      .mockResolvedValueOnce(appsResult("t-1", ["Notes"], "r-list"))
      .mockResolvedValueOnce({ type: "command_result", reqId: "r-fail", ok: false, error: { code: "unavailable", reason: "host_busy", message: "Host temporarily busy.", retryable: true } });

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    await act(async () => { revokeBtn.click(); });

    expect(container.textContent).toContain("Notes");
    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Host temporarily busy.");
    expect(revokeBtn.disabled).toBe(false);
  });

  it("synchronously masks stale apps from thread A on switch to thread B and ignores late thread A responses", async () => {
    const { client, command } = makeMockClient(true);
    const listA = deferred<CommandResult>();
    const listB = deferred<CommandResult>();
    command.mockImplementationOnce(() => listA.promise).mockImplementationOnce(() => listB.promise);

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));

    await act(async () => {
      listA.resolve(appsResult("thread-A", ["Notes"], "r-a"));
      await listA.promise;
    });
    expect(container.textContent).toContain("Notes");

    act(() => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }) }));
    });
    expect(container.textContent).not.toContain("Notes");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    await act(async () => {
      listB.resolve(appsResult("thread-B", ["Calendar"], "r-b"));
      await listB.promise;
    });
    expect(container.textContent).toContain("Calendar");
    expect(container.textContent).not.toContain("Notes");
  });

  it("ignores a late revoke response from thread A after switching to thread B", async () => {
    const { client, command } = makeMockClient(true);
    const revokeA = deferred<CommandResult>();
    command
      .mockResolvedValueOnce(appsResult("thread-A", ["Notes"], "r-a"))
      .mockImplementationOnce(() => revokeA.promise)
      .mockResolvedValueOnce(appsResult("thread-B", ["Safari"], "r-b"));

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    act(() => { revokeBtn.click(); });

    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }) }));
    });
    expect(container.textContent).toContain("Safari");
    expect(container.textContent).not.toContain("Notes");

    await act(async () => {
      revokeA.resolve(appsResult("thread-A", [], "r-a-revoke"));
      await revokeA.promise;
    });
    expect(container.textContent).toContain("Safari");
  });

  it("does not wedge thread B in loading when thread A's in-flight revoke resolves before thread B's list", async () => {
    const { client, command } = makeMockClient(true);
    const revokeA = deferred<CommandResult>();
    const listB = deferred<CommandResult>();
    command
      .mockResolvedValueOnce(appsResult("thread-A", ["Notes"], "r-a"))
      .mockImplementationOnce(() => revokeA.promise)
      .mockImplementationOnce(() => listB.promise);

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    act(() => { revokeBtn.click(); });

    act(() => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }) }));
    });
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    await act(async () => {
      revokeA.resolve(appsResult("thread-A", [], "r-a-revoke"));
      await revokeA.promise;
    });

    await act(async () => {
      listB.resolve(appsResult("thread-B", ["Calendar"], "r-b"));
      await listB.promise;
    });
    expect(container.querySelector('[aria-busy="true"]')).toBeNull();
    expect(container.textContent).toContain("Calendar");
    expect(container.textContent).not.toContain("Notes");
  });

  it("hides immediately when host_status.computerUseApps drops from true to false", async () => {
    const { client, command, setCapability } = makeMockClient(true);
    command.mockResolvedValueOnce({
      type: "command_result",
      reqId: "r-1",
      ok: true,
      value: { computerUseApps: { threadId: "t-1", apps: [{ app: "Notes" }] } },
    });

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});
    expect(container.textContent).toContain("Notes");

    act(() => {
      setCapability(false);
    });
    expect(container.textContent).toBe("");
  });

  it("renders inside V1ThreadDetailsPopover backed by FakeHost and HostClient end-to-end", async () => {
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
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: ["Notes", "Safari"] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await new Promise((resolve) => setTimeout(resolve, 10));

    const fixture = thread_card__example as unknown as ThreadCard;
    const card: ThreadCard = { ...fixture, id: threadId, projectId: null };

    const { container } = renderWithClient(
      client,
      createElement(V1StartedThreadDetailsProvider, null,
        createElement(V1ThreadDetailsPopover, { threadId, card, cards: { [threadId]: card } }),
        createElement(V1StartedThreadCanvas, { threadId, card, cards: { [threadId]: card } },
          createElement("div", null, "Started thread body")),
      ),
    );

    const toggle = container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    await act(async () => {
      toggle.click();
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const popover = document.querySelector<HTMLElement>('[data-thread-details-panel="popover"]');
    expect(popover).not.toBeNull();
    expect(popover!.textContent).toContain("Apps GOAT may control in this conversation");
    expect(popover!.textContent).toContain("Notes");
    expect(popover!.textContent).toContain("Safari");

    const revokeNotes = popover!.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    await act(async () => {
      revokeNotes.click();
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    expect(popover!.textContent).not.toContain("Notes");
    expect(popover!.textContent).toContain("Safari");
  });
});
