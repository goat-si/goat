// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ComputerUseAppsSection } from "./ComputerUseAppsSection.tsx";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function pendingCommand() {
  return Promise.withResolvers<CommandResult>();
}

function reply(pending: ReturnType<typeof pendingCommand>, result: CommandResult) {
  return act(async () => {
    pending.resolve(result);
    await pending.promise;
  });
}

function advance(ms: number) {
  return act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function setRetryClock(jitter = 0.5) {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(jitter);
}

function appsResult(threadId: string, apps: ReadonlyArray<string>, reqId = "r"): CommandResult {
  const computerUseApps = { threadId, apps: apps.map((app) => ({ app })) };
  return { type: "command_result", reqId, ok: true, value: { computerUseApps } };
}

function deniedResult(reqId = "r-denied", message = "Denied"): CommandResult {
  return {
    type: "command_result", reqId, ok: false,
    error: { code: "permission_denied", reason: "denied", message, retryable: false },
  };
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

type Outbox = Array<{ target: { threadId: string }; status: string }>;

function history(
  lines: Array<Record<string, unknown>>,
  { caughtUp = true, hasOlder = false, ...extra }: {
    caughtUp?: boolean;
    hasOlder?: boolean;
    running?: Record<string, unknown>;
  } = {},
  outbox: Outbox = [],
) {
  return { outbox, state: { threads: { t: { caughtUp, hasOlder, lines, ...extra } } } };
}

function watchHistory(client: HostClient, getSnapshot: () => ReturnType<typeof history>) {
  const listeners = new Set<() => void>();
  Object.assign(client, {
    subscribe(cb: () => void) {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    getSnapshot,
  });
  return () => listeners.forEach((cb) => cb());
}

function checkpointHistory() {
  return history([{ seq: 1, type: "thread.created" }, { seq: 2, type: "checkpoint" }]);
}

function withOutbox(client: HostClient) {
  let outbox: Outbox = [];
  const lines = [{ seq: 1, type: "item.completed", item: { id: "c1", type: "screen_cell" } }];
  const notify = watchHistory(client, () => history(lines, {}, outbox));
  return () => {
    outbox = [{ target: { threadId: "t" }, status: "sending" }];
    act(notify);
    outbox = [];
    return act(async () => { notify(); });
  };
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function renderWithClient(client: HostClient | null, element: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  function rerender(node: React.ReactElement) {
    const value = client && { client, now: () => new Date(), desktop: false, build: null };
    root.render(value ? <HostProvider value={value}>{node}</HostProvider> : node);
  }
  act(() => rerender(element));
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, rerender };
}

function renderApps(client: HostClient | null, threadId = "t") {
  const section = (id: string) => <ComputerUseAppsSection threadId={id} />;
  const { container, rerender } = renderWithClient(client, section(threadId));
  return { container, switchThread: (id: string) => rerender(section(id)) };
}

describe("ComputerUseAppsSection", () => {
  it("skips only proven complete history and waits for this thread's outbox", async () => {
    const { client, command } = makeMockClient(true);
    let snapshot = history([{ seq: 1, type: "thread.created" }]);
    const notify = watchHistory(client, () => snapshot);
    command.mockResolvedValue(appsResult("t", []));
    renderApps(client);
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    act(() => {
      const sending = [{ target: { threadId: "t" }, status: "sending" }];
      snapshot = history(snapshot.state.threads.t.lines, { hasOlder: true }, sending);
      notify();
    });
    expect(command).not.toHaveBeenCalled();
    await act(async () => {
      snapshot = { ...snapshot, outbox: [] };
      notify();
    });
    expect(command).toHaveBeenCalledTimes(1);
    act(() => {
      snapshot = { ...snapshot };
      notify();
    });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("skips complete empty history but reads when computer use starts without a grant", async () => {
    const { client, command } = makeMockClient(true);
    let running: Record<string, unknown> = {};
    const notify = watchHistory(client, () => history([], { running }));
    command.mockResolvedValue(appsResult("t", []));
    renderApps(client);
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    await act(async () => {
      running = { cell: { id: "cell", type: "screen_cell" } };
      notify();
    });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("treats a complete contiguous history with checkpoint lines and no CUA activity as inactive without issuing a read", async () => {
    const { client, command } = makeMockClient(true);
    const snapshot = history([
      { seq: 1, type: "thread.created" },
      { seq: 2, type: "run.started" },
      { seq: 3, type: "run.finished" },
      { seq: 4, type: "checkpoint" },
    ]);
    Object.assign(client, {
      subscribe: () => () => {},
      getSnapshot: () => snapshot,
    });
    const { container } = renderApps(client);
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("waits for an in-flight thread replay (caughtUp: false) before deciding whether to issue a read", async () => {
    const { client, command } = makeMockClient(true);
    let snapshot = history([], { caughtUp: false });
    const notify = watchHistory(client, () => snapshot);
    const { container } = renderApps(client);
    await act(async () => {});
    // While replay is in flight, must NOT fire list_computer_use_apps and must NOT show empty copy.
    expect(command).not.toHaveBeenCalled();
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    // Once replay catches up with complete contiguous history (including checkpoint) and no CUA activity:
    await act(async () => {
      snapshot = checkpointHistory();
      notify();
    });
    expect(command).not.toHaveBeenCalled();
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("still reads when replay starts at a checkpoint after seq 1", async () => {
    const { client, command } = makeMockClient(true);
    Object.assign(client, {
      subscribe: () => () => {},
      getSnapshot: () => history([{ seq: 10, type: "checkpoint" }], { hasOlder: true }),
    });
    command.mockResolvedValueOnce(appsResult("t", ["Notes"], "r-cp"));
    const { container } = renderApps(client);
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Notes");
  });

  it("models loading -> slow/retrying -> error cleanly across hanging timeouts and dispatches a fresh read on manual Retry", async () => {
    setRetryClock();
    const { client, command } = makeMockClient(true);
    const hanging = pendingCommand();
    command
      .mockImplementationOnce(() => hanging.promise)
      .mockImplementationOnce(() => pendingCommand().promise)
      .mockImplementationOnce(() => pendingCommand().promise)
      .mockImplementationOnce(() => pendingCommand().promise);
    const { container } = renderApps(client);

    // (a1) 0-300ms: heading + 32px blank spacer row with aria-busy="true", no text/spinner, no empty copy.
    const spacer = container.querySelector('[aria-busy="true"]');
    expect(spacer).not.toBeNull();
    expect(spacer?.textContent).toBe("");
    expect(container.textContent).not.toContain("No apps");
    expect(container.textContent).not.toContain("Loading allowed apps");

    // (a2) >300ms: muted loading row.
    await advance(300);
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[role="status"]')?.textContent).toBe("");

    // Attempt 0 hangs past its 2.5s per-attempt deadline -> retries silently while keeping "Loading allowed apps…" until 5s.
    await advance(2_200);
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[role="alert"]')).toBeNull();

    // Retry 1 fires at t=3.0s (+500ms), transitions to "Still loading allowed apps…" at t=5.0s;
    // Retry 2 fires at 5.5s (+1s), Retry 3 fires at 9.0s (+2s) -> all 4 attempts run within the 10s budget!
    await advance(500);
    expect(command).toHaveBeenCalledTimes(2);
    await advance(2_000);
    expect(container.textContent).toContain("Still loading allowed apps…");
    await advance(500);
    expect(command).toHaveBeenCalledTimes(3);
    await advance(3_500);
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).toContain("Still loading allowed apps…");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");

    await advance(1_000);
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
    const retryDeferred = pendingCommand();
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

    await reply(retryDeferred, appsResult("t", ["Notes"], "r-ok"));
    expect(container.textContent).toContain("Notes");
    expect(container.querySelector("h3")?.getAttribute("tabindex")).toBe("-1");
    expect(document.activeElement).toBe(container.querySelector("h3"));
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Loaded allowed apps.");
  });

  it("holds the >300ms loading row for at least 400ms to prevent flicker", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const slow = pendingCommand();
    command.mockImplementationOnce(() => slow.promise);
    const { container } = renderApps(client, "t-hold");

    await advance(300);
    expect(container.textContent).toContain("Loading allowed apps…");

    // Resolves 50ms after loading text appeared; must hold until 400ms elapsed from 300ms (t=700ms).
    await advance(50);
    await reply(slow, appsResult("t-hold", ["Safari"], "r-hold"));
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("Safari");

    await advance(349);
    expect(container.textContent).toContain("Loading allowed apps…");

    await advance(1);
    expect(container.textContent).toContain("Safari");
  });

  it("skips silent retries immediately on 4xx or permission errors", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    command.mockResolvedValue(deniedResult("r-perm", "Permission denied"));
    const { container } = renderApps(client, "t-perm");
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    await advance(10_000);
    expect(command).toHaveBeenCalledTimes(1);
    // Window focus must not spam retries after a permanent 4xx/permission error.
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("caps silent retries at the 10-second total retry window and retries on window focus for transient errors", async () => {
    setRetryClock();
    const { client, command } = makeMockClient(true);
    command.mockImplementation(() => pendingCommand().promise);
    const { container } = renderApps(client, "t-cap");

    // Advance straight through the 10s window: reaches final error within 10s with bounded retries.
    await advance(10_000);
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).toContain("Couldn't load allowed apps.");

    // Transient error allows focus-triggered recovery (fresh command, never reusing timed-out flight).
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(5);
  });

  it("never shows confirmed-empty copy while retrying or failing after a previous empty read", async () => {
    const { client, command } = makeMockClient(true);
    const refreshViaOutbox = withOutbox(client);
    const retryDeferred = pendingCommand();
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-empty-1"))
      .mockResolvedValueOnce(deniedResult("r-fail-2"))
      .mockImplementationOnce(() => retryDeferred.promise);

    const { container } = renderApps(client);
    await act(async () => {});
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();

    // Trigger refresh via outbox pending -> idle; refresh fails -> must show error section, NOT confirmed-empty copy.
    await refreshViaOutbox();
    expect(container.querySelector("[data-computer-use-apps-section]")).not.toBeNull();
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    expect(container.textContent).not.toContain("No apps are always allowed");

    // Click manual Retry -> while "Trying again…" is visible, confirmed-empty copy must stay hidden.
    const retryBtn = container.querySelector<HTMLButtonElement>("button")!;
    act(() => { retryBtn.click(); });
    expect(retryBtn.querySelector('[data-retry-label]')?.textContent).toBe("Trying again…");
    expect(container.textContent).not.toContain("No apps are always allowed");

    // After manual Retry succeeds with 0 apps, visual section hides while polite status announces empty result.
    await reply(retryDeferred, appsResult("t", [], "r-empty-3"));
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.querySelector('[role="status"]')?.textContent).toContain("No apps are always allowed in this conversation.");
  });

  it("holds the loading row for at least 400ms across a slow pending replay catching up to inactive", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    let snapshot = history([], { caughtUp: false });
    const notify = watchHistory(client, () => snapshot);
    const { container } = renderApps(client);
    await advance(300);
    expect(container.textContent).toContain("Loading allowed apps…");

    // Replay catches up to inactive 10ms later (t=310ms): must keep Loading visible until t=700ms (>=400ms hold).
    await advance(10);
    snapshot = checkpointHistory();
    await act(async () => { notify(); });
    expect(command).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("No apps are always allowed");

    await advance(389);
    expect(container.textContent).toContain("Loading allowed apps…");

    await advance(1);
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("keeps the 0-300ms blank spacer during fast transient retries and does not flash Still loading before 300ms", async () => {
    setRetryClock();
    const { client, command } = makeMockClient(true);
    command.mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(appsResult("t-fast-retry", ["Notes"], "r-ok"));
    const { container } = renderApps(client, "t-fast-retry");
    await act(async () => {});
    expect(container.querySelector('[data-computer-use-apps-loading-spacer]')).not.toBeNull();
    expect(container.textContent).not.toContain("Still loading");
    expect(container.textContent).not.toContain("No apps");

    await advance(299);
    expect(container.textContent).not.toContain("Still loading");

    await advance(1);
    expect(container.textContent).toContain("Loading allowed apps…");
    expect(container.textContent).not.toContain("Still loading");

    await advance(200);
    expect(container.textContent).toContain("Loading allowed apps…");
    await advance(200);
    expect(container.textContent).toContain("Notes");
  });

  it("does not steal focus when the user moved focus outside the section before manual Retry succeeds", async () => {
    const { client, command } = makeMockClient(true);
    const retryDeferred = pendingCommand();
    command
      .mockResolvedValueOnce(deniedResult("r-err"))
      .mockImplementationOnce(() => retryDeferred.promise);
    const { container } = renderApps(client, "t-focus");
    await act(async () => {});

    const outside = document.createElement("input");
    document.body.appendChild(outside);
    const retryBtn = container.querySelector<HTMLButtonElement>("button")!;
    act(() => { retryBtn.click(); });
    outside.focus();
    expect(document.activeElement).toBe(outside);

    await reply(retryDeferred, appsResult("t-focus", [], "r-ok"));
    expect(document.activeElement).toBe(outside);
    expect(container.textContent).toContain("No apps are always allowed in this conversation.");
  });

  it("shows initial load error rather than refresh error when an inactive thread gains CUA activity and its first read fails", async () => {
    const { client, command } = makeMockClient(true);
    let lines: Array<Record<string, unknown>> = [{ seq: 1, type: "thread.created" }];
    const notify = watchHistory(client, () => history(lines));
    command.mockResolvedValue(deniedResult("r-fail"));

    const { container } = renderApps(client);
    await act(async () => {});
    expect(command).not.toHaveBeenCalled();

    // CUA starts on this thread; first real read fails -> must show initial loadError, NOT "Showing the last list we loaded".
    lines = [{ seq: 1, type: "thread.created" }, { seq: 2, type: "item.completed", item: { id: "c1", type: "screen_cell" } }];
    await act(async () => { notify(); });
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Couldn't load allowed apps.");
    expect(container.textContent).not.toContain("Showing the last list we loaded");
    expect(container.textContent).not.toContain("No apps are always allowed");
  });

  it("keeps last-known apps and renders muted refresh error footer with Retry when refresh fails", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const refreshViaOutbox = withOutbox(client);
    command.mockResolvedValueOnce(appsResult("t", ["Notes"], "r-1")).mockResolvedValue(deniedResult("r-2"));

    const { container } = renderApps(client);
    await act(async () => {});
    expect(container.textContent).toContain("Notes");

    await refreshViaOutbox();
    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Couldn't refresh. Showing the last list we loaded.");
    expect(container.textContent).toContain("Retry");
  });

  it("localizes heading, loading, error, empty hint with real approval label, and revoke controls in Korean", async () => {
    setRetryClock();
    setWebLocaleForTest("ko");
    const { client, command } = makeMockClient(true);
    const pending1 = pendingCommand();
    const pending2 = pendingCommand();
    command.mockImplementationOnce(() => pending1.promise).mockImplementationOnce(() => pending2.promise);

    const { container } = renderApps(client, "t-ko");
    expect(container.textContent).toContain("이 대화에서 GOAT가 제어할 수 있는 앱");

    await advance(300);
    expect(container.textContent).toContain("허용된 앱을 불러오는 중이에요…");

    // At 5s threshold (with silent retries in flight), transitions to Korean still-loading copy.
    await advance(4_700);
    expect(container.textContent).toContain("아직 허용된 앱을 불러오는 중이에요…");

    await reply(pending2, appsResult("t-ko", [], "r-ko-empty"));
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("shares one outstanding read and subsequent retry across two concurrent observers of the same thread", async () => {
    setRetryClock();
    const { client, command } = makeMockClient(true);
    const firstFlight = pendingCommand();
    const retryFlight = pendingCommand();
    command.mockImplementationOnce(() => firstFlight.promise).mockImplementationOnce(() => retryFlight.promise);

    const first = renderApps(client);
    const second = renderApps(client);
    expect(command).toHaveBeenCalledTimes(1);

    // Transient failure triggers a shared retry at +500ms (must NOT issue overlapping retries).
    await act(async () => { firstFlight.reject(new Error("offline")); });
    await advance(500);
    expect(command).toHaveBeenCalledTimes(2);

    await reply(retryFlight, appsResult("t", ["Notes"], "r"));
    // Hold >=400ms from 300ms loading text.
    await advance(200);
    expect(first.container.textContent).toContain("Notes");
    expect(second.container.textContent).toContain("Notes");
  });

  it("accepts a slow 3-second valid reply from attempt 0 within the 10-second window instead of discarding it", async () => {
    setRetryClock();
    const { client, command } = makeMockClient(true);
    const slowAttempt0 = pendingCommand();
    command.mockImplementationOnce(() => slowAttempt0.promise).mockImplementation(() => pendingCommand().promise);

    const { container } = renderApps(client, "t-3s");
    await advance(300);
    expect(container.textContent).toContain("Loading allowed apps…");

    // Attempt 0 exceeds its 2.5s hedge deadline, then delivers a valid reply at t=3.0s.
    await advance(2_700);
    expect(container.textContent).toContain("Loading allowed apps…");
    await reply(slowAttempt0, appsResult("t-3s", ["Notes"], "r-3s"));
    expect(container.textContent).toContain("Notes");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");
  });

  it("refreshes the list when an Always allow approval resolves after request.opened already triggered an empty read", async () => {
    const { client, command } = makeMockClient(true);
    let lines: Array<Record<string, unknown>> = [
      { seq: 1, type: "thread.created" },
      { seq: 2, type: "request.opened", requestId: "req-cua-1", computerUseApp: { app: "Notes" } },
    ];
    const notify = watchHistory(client, () => history(lines));
    command
      .mockResolvedValueOnce(appsResult("t", [], "r-before"))
      .mockResolvedValueOnce(appsResult("t", ["Notes"], "r-after"));

    const { container } = renderApps(client);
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
    await act(async () => { notify(); });
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Notes");
    expect(container.querySelector('button[aria-label="Revoke Notes"]')).not.toBeNull();
  });

  it("keeps accepting a valid 9.5s reply under minimum jitter after the last hedge expires, and aborts retries on a late 4xx denial", async () => {
    setRetryClock(0);
    const { client, command } = makeMockClient(true);
    const attempt0 = pendingCommand();
    const attempt3 = pendingCommand();
    command
      .mockImplementationOnce(() => attempt0.promise)
      .mockImplementationOnce(() => pendingCommand().promise)
      .mockImplementationOnce(() => pendingCommand().promise)
      .mockImplementationOnce(() => attempt3.promise);

    const { container } = renderApps(client, "t-min-jitter");
    // With minimum jitter (0.4s/0.8s/1.6s), attempt 3 starts at 8.3s; a transient unavailable at 8.4s must NOT
    // discard attempt 0's still-outstanding valid reply arriving at 9.5s.
    await advance(8_400);
    expect(command).toHaveBeenCalledTimes(4);
    await reply(attempt3, {
      type: "command_result",
      reqId: "r-unavail",
      ok: false,
      error: { code: "unavailable", reason: "busy", message: "Busy", retryable: true },
    });
    expect(container.textContent).toContain("Still loading allowed apps…");
    expect(container.textContent).not.toContain("Couldn't load allowed apps.");

    await advance(1_100);
    await reply(attempt0, appsResult("t-min-jitter", ["Notes"], "r-95"));
    expect(container.textContent).toContain("Notes");

    // Late permission_denied at 2.6s (just after 2.5s hedge) must abort remaining silent retries immediately.
    const lateDenial = pendingCommand();
    const lateClient = makeMockClient(true);
    lateClient.command.mockImplementationOnce(() => lateDenial.promise).mockImplementation(() => pendingCommand().promise);
    const lateView = renderApps(lateClient.client, "t-late-4xx");
    await advance(2_600);
    expect(lateClient.command).toHaveBeenCalledTimes(1);
    await reply(lateDenial, deniedResult());
    expect(lateView.container.textContent).toContain("Couldn't load allowed apps.");
    await advance(10_000);
    expect(lateClient.command).toHaveBeenCalledTimes(1);
  });

  it("hides cleanly and sends zero commands when host_status.computerUseApps is false or client is absent", async () => {
    const noClient = renderApps(null, "t-1");
    expect(noClient.container.textContent).toBe("");

    const { client, command } = makeMockClient(false);
    const { container } = renderApps(client, "t-1");
    await act(async () => {});
    expect(container.textContent).toBe("");
    expect(command).not.toHaveBeenCalled();
  });

  it("loads approved apps via list_computer_use_apps and hides the section when none are granted", async () => {
    const { client, command } = makeMockClient(true);
    command.mockResolvedValueOnce(appsResult("t-empty", [], "r-empty"));

    const { container } = renderApps(client, "t-empty");
    await act(async () => {});

    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "list_computer_use_apps", threadId: "t-empty" });
    expect(container.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(container.textContent).toBe("");
  });

  it("revokes an app with exact {threadId, app}, guards double-clicks while in-flight, and updates from payload", async () => {
    const { client, command } = makeMockClient(true);
    const revokeDeferred = pendingCommand();
    command.mockResolvedValueOnce(appsResult("t-1", ["Notes", "Safari"], "r-list")).mockImplementationOnce(() => revokeDeferred.promise);

    const { container } = renderApps(client, "t-1");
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

    await reply(revokeDeferred, appsResult("t-1", ["Safari"], "r-revoke"));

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

    const { container } = renderApps(client, "t-1");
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
    const listA = pendingCommand();
    const listB = pendingCommand();
    command.mockImplementationOnce(() => listA.promise).mockImplementationOnce(() => listB.promise);

    const { container, switchThread } = renderApps(client, "thread-A");

    await reply(listA, appsResult("thread-A", ["Notes"], "r-a"));
    expect(container.textContent).toContain("Notes");

    act(() => switchThread("thread-B"));
    expect(container.textContent).not.toContain("Notes");
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    await reply(listB, appsResult("thread-B", ["Calendar"], "r-b"));
    expect(container.textContent).toContain("Calendar");
    expect(container.textContent).not.toContain("Notes");
  });

  function pendingRevoke(nextList: () => Promise<CommandResult>) {
    const { client, command } = makeMockClient(true);
    const revokeA = pendingCommand();
    command
      .mockResolvedValueOnce(appsResult("thread-A", ["Notes"], "r-a"))
      .mockImplementationOnce(() => revokeA.promise)
      .mockImplementationOnce(nextList);

    const { container, switchThread } = renderApps(client, "thread-A");
    const revoke = () => container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!.click();
    return { container, switchThread, revoke, revokeA };
  }

  it("ignores a late revoke response from thread A after switching to thread B", async () => {
    const listB = appsResult("thread-B", ["Safari"], "r-b");
    const { container, switchThread, revoke, revokeA } = pendingRevoke(async () => listB);
    await act(async () => {});
    act(revoke);
    await act(async () => switchThread("thread-B"));
    expect(container.textContent).toContain("Safari");
    expect(container.textContent).not.toContain("Notes");

    await reply(revokeA, appsResult("thread-A", [], "r-a-revoke"));
    expect(container.textContent).toContain("Safari");
  });

  it("does not wedge thread B in loading when thread A's in-flight revoke resolves before thread B's list", async () => {
    const listB = pendingCommand();
    const { container, switchThread, revoke, revokeA } = pendingRevoke(() => listB.promise);
    await act(async () => {});
    act(revoke);
    act(() => switchThread("thread-B"));
    expect(container.textContent).not.toContain("No apps");
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();

    await reply(revokeA, appsResult("thread-A", [], "r-a-revoke"));

    await reply(listB, appsResult("thread-B", ["Calendar"], "r-b"));
    expect(container.querySelector('[aria-busy="true"]')).toBeNull();
    expect(container.textContent).toContain("Calendar");
    expect(container.textContent).not.toContain("Notes");
  });

  it("hides immediately when host_status.computerUseApps drops from true to false", async () => {
    const { client, command, setCapability } = makeMockClient(true);
    command.mockResolvedValueOnce(appsResult("t-1", ["Notes"], "r-1"));
    const { container } = renderApps(client, "t-1");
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
        createElement(V1StartedThreadCanvas, { threadId, card, cards: { [threadId]: card } } as unknown as Parameters<typeof V1StartedThreadCanvas>[0],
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
