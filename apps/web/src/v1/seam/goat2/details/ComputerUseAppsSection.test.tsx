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

  it("keeps slow reads quiet and retries failures at 2, 5 and 15 seconds before offering retry", async () => {
    vi.useFakeTimers();
    const { client, command } = makeMockClient(true);
    const slow = deferred<CommandResult>();
    command.mockImplementationOnce(() => slow.promise).mockRejectedValue(new Error("offline"));
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.textContent).toContain("No apps always allowed in this conversation.");
    expect(container.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
    await act(async () => { slow.reject(new Error("offline")); });
    for (const delay of [2_000, 5_000, 15_000]) {
      expect(container.textContent).not.toContain("Could not load approved apps");
      await act(async () => { await vi.advanceTimersByTimeAsync(delay); });
    }
    expect(command).toHaveBeenCalledTimes(4);
    expect(container.textContent).toContain("Could not load approved apps");
    expect(container.textContent).toContain("Retry");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(command).toHaveBeenCalledTimes(5);
  });

  it("shares one outstanding read when a thread is reopened while its previous read is pending", async () => {
    const { client, command } = makeMockClient(true);
    const pending = deferred<CommandResult>();
    command.mockImplementation(() => pending.promise);
    const first = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    const second = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t" }));
    expect(command).toHaveBeenCalledTimes(1);
    await act(async () => {
      pending.resolve({ type: "command_result", reqId: "r", ok: true, value: { computerUseApps: { threadId: "t", apps: [{ app: "Notes" }] } } });
      await pending.promise;
    });
    expect(first.container.textContent).toContain("Notes");
    expect(second.container.textContent).toContain("Notes");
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

  it("loads approved apps via list_computer_use_apps and renders clean empty state when none are granted", async () => {
    const { client, command } = makeMockClient(true);
    command.mockResolvedValueOnce({
      type: "command_result",
      reqId: "r-empty",
      ok: true,
      value: { computerUseApps: { threadId: "t-empty", apps: [] } },
    });

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-empty" }));
    await act(async () => {});

    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "list_computer_use_apps", threadId: "t-empty" });
    expect(container.textContent).toContain("Apps GOAT may control in this conversation");
    expect(container.textContent).toMatch(/no apps/i);
  });

  it("revokes an app with exact {threadId, app}, guards double-clicks while in-flight, and updates from payload", async () => {
    const { client, command } = makeMockClient(true);
    const revokeDeferred = deferred<CommandResult>();
    command
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-list",
        ok: true,
        value: {
          computerUseApps: {
            threadId: "t-1",
            apps: [{ app: "Notes" }, { app: "Safari" }],
          },
        },
      })
      .mockImplementationOnce(() => revokeDeferred.promise);

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});

    expect(container.textContent).toContain("Notes");
    expect(container.textContent).toContain("Safari");

    const notesRevoke = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]');
    const safariRevoke = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Safari"]');
    expect(notesRevoke).not.toBeNull();
    expect(safariRevoke).not.toBeNull();

    // Double-click rapidly while in-flight: must only send one revoke_computer_use_app command.
    act(() => {
      notesRevoke!.click();
      notesRevoke!.click();
    });

    expect(command).toHaveBeenCalledTimes(2);
    expect(command).toHaveBeenNthCalledWith(
      2,
      { type: "revoke_computer_use_app", threadId: "t-1", app: "Notes" },
    );
    expect(notesRevoke!.disabled).toBe(true);
    expect(safariRevoke!.disabled).toBe(true);
    expect(notesRevoke!.textContent).toContain("Revoking");

    await act(async () => {
      revokeDeferred.resolve({
        type: "command_result",
        reqId: "r-revoke",
        ok: true,
        value: {
          computerUseApps: {
            threadId: "t-1",
            apps: [{ app: "Safari" }],
          },
        },
      });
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
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-list",
        ok: true,
        value: { computerUseApps: { threadId: "t-1", apps: [{ app: "Notes" }] } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-fail",
        ok: false,
        error: { code: "unavailable", reason: "host_busy", message: "Host temporarily busy.", retryable: true },
      });

    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    await act(async () => {
      revokeBtn.click();
    });

    expect(container.textContent).toContain("Notes");
    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Host temporarily busy.");
    expect(revokeBtn.disabled).toBe(false);
  });

  it("synchronously masks stale apps from thread A on switch to thread B and ignores late thread A responses", async () => {
    const { client, command } = makeMockClient(true);
    const listA = deferred<CommandResult>();
    const listB = deferred<CommandResult>();
    command
      .mockImplementationOnce(() => listA.promise)
      .mockImplementationOnce(() => listB.promise);

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));

    // Resolve thread A with "Notes".
    await act(async () => {
      listA.resolve({
        type: "command_result",
        reqId: "r-a",
        ok: true,
        value: { computerUseApps: { threadId: "thread-A", apps: [{ app: "Notes" }] } },
      });
      await listA.promise;
    });
    expect(container.textContent).toContain("Notes");

    // Switch prop to thread B while listB is still pending.
    // On the very first render after switch, "Notes" MUST NOT flash!
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }),
        }),
      );
    });
    expect(container.textContent).not.toContain("Notes");
    expect(container.textContent).toContain("No apps always allowed in this conversation.");

    // Now resolve thread B with "Calendar".
    await act(async () => {
      listB.resolve({
        type: "command_result",
        reqId: "r-b",
        ok: true,
        value: { computerUseApps: { threadId: "thread-B", apps: [{ app: "Calendar" }] } },
      });
      await listB.promise;
    });
    expect(container.textContent).toContain("Calendar");
    expect(container.textContent).not.toContain("Notes");
  });

  it("ignores a late revoke response from thread A after switching to thread B", async () => {
    const { client, command } = makeMockClient(true);
    const revokeA = deferred<CommandResult>();
    command
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-a",
        ok: true,
        value: { computerUseApps: { threadId: "thread-A", apps: [{ app: "Notes" }] } },
      })
      .mockImplementationOnce(() => revokeA.promise)
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-b",
        ok: true,
        value: { computerUseApps: { threadId: "thread-B", apps: [{ app: "Safari" }] } },
      });

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    act(() => {
      revokeBtn.click();
    });

    // Switch to thread B while thread A's revoke is still in-flight.
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }),
        }),
      );
    });
    expect(container.textContent).toContain("Safari");
    expect(container.textContent).not.toContain("Notes");

    // Late resolution of thread A's revoke must not overwrite thread B's list.
    await act(async () => {
      revokeA.resolve({
        type: "command_result",
        reqId: "r-a-revoke",
        ok: true,
        value: { computerUseApps: { threadId: "thread-A", apps: [] } },
      });
      await revokeA.promise;
    });
    expect(container.textContent).toContain("Safari");
  });

  it("does not wedge thread B in loading when thread A's in-flight revoke resolves before thread B's list", async () => {
    const { client, command } = makeMockClient(true);
    const revokeA = deferred<CommandResult>();
    const listB = deferred<CommandResult>();
    command
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-a",
        ok: true,
        value: { computerUseApps: { threadId: "thread-A", apps: [{ app: "Notes" }] } },
      })
      .mockImplementationOnce(() => revokeA.promise)
      .mockImplementationOnce(() => listB.promise);

    const { container, root } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "thread-A" }));
    await act(async () => {});

    const revokeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke Notes"]')!;
    act(() => {
      revokeBtn.click();
    });

    // Switch to thread B while both thread A's revoke and thread B's list are in flight.
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(ComputerUseAppsSection, { threadId: "thread-B" }),
        }),
      );
    });
    expect(container.textContent).toContain("No apps always allowed in this conversation.");

    // Thread A's revoke resolves first (FIFO WebSocket order).
    await act(async () => {
      revokeA.resolve({
        type: "command_result",
        reqId: "r-a-revoke",
        ok: true,
        value: { computerUseApps: { threadId: "thread-A", apps: [] } },
      });
      await revokeA.promise;
    });

    // Thread B's list then resolves and must render instead of staying stuck loading.
    await act(async () => {
      listB.resolve({
        type: "command_result",
        reqId: "r-b",
        ok: true,
        value: { computerUseApps: { threadId: "thread-B", apps: [{ app: "Calendar" }] } },
      });
      await listB.promise;
    });
    expect(container.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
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
