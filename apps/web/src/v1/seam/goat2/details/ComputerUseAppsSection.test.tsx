// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { App } from "../../../../App.tsx";
import { UiStore } from "../../../../ui-state/uiState.ts";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ClientFrame, CommandBody, CommandResult, HostFrame } from "../../../../host/wire.ts";
import { ComputerUseAppsSection } from "./ComputerUseAppsSection.tsx";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (!Element.prototype.getAnimations) Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });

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
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();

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
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();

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

  it.each([false, true])("settles after the full panel subtree remounts (StrictMode=%s)", async (strict) => {
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({
        matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {},
        addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false,
      }) });
    }
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const watch = vi.spyOn(client, "watchComputerUseAppsCapability");
    const send = vi.spyOn(fake, "send");
    await new Promise((resolve) => setTimeout(resolve, 10));
    const card = { ...(thread_card__example as unknown as ThreadCard), id: threadId, projectId: null };
    const panel = () => createElement(V1StartedThreadDetailsProvider, null,
      createElement(V1ThreadDetailsPopover, { threadId, card, cards: { [threadId]: card } }),
      createElement(V1StartedThreadCanvas, { threadId, card, cards: { [threadId]: card } },
        createElement("div", null, "Started thread body")));
    const wrap = (visible: boolean) => createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: strict ? createElement(StrictMode, null, visible ? panel() : null) : visible ? panel() : null,
    });
    const { container, root } = renderWithClient(null, wrap(true));
    const settle = async () => { await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)); }); };
    const toggle = () => container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    const reads = () => send.mock.calls.map(([frame]) => frame).filter((frame) => frame.type === "list_computer_use_apps");
    await act(async () => { toggle().click(); });
    await settle();
    expect(document.body.textContent).toContain("No apps always allowed in this conversation.");
    const first = reads().length;
    expect(first).toBeGreaterThan(0);
    expect(watch).toHaveBeenCalled();
    await act(async () => { toggle().click(); });
    await settle();
    const closedPanel = document.querySelector<HTMLElement>('[data-thread-details-panel="popover"]');
    // Base UI may retain the popup while closing; inspect visibility separately from subtree removal.
    if (closedPanel) expect(closedPanel.closest('[hidden], [data-closed], [aria-hidden="true"]')).not.toBeNull();
    await act(async () => { toggle().click(); });
    await settle();
    expect(document.body.textContent).toContain("No apps always allowed in this conversation.");
    const beforeUnmount = reads().length;
    await act(async () => { root.render(wrap(false)); });
    expect(container.querySelector('[data-started-thread-canvas]')).toBeNull();
    await act(async () => { root.render(wrap(true)); });
    // The persisted panel may be closed; open it if needed.
    if (!document.body.textContent?.includes("No apps always allowed in this conversation.")) {
      await act(async () => { toggle().click(); });
    }
    await settle();
    expect(reads().length).toBeGreaterThan(beforeUnmount);
    expect(document.body.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
    expect(document.body.textContent).toContain("No apps always allowed in this conversation.");
  });

  it.each(["old-first", "new-first"])("ignores a torn-down request when replies arrive %s", async (order) => {
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const originalSend = fake.send.bind(fake);
    const held: Array<Extract<ClientFrame, { type: "list_computer_use_apps" }>> = [];
    vi.spyOn(fake, "send").mockImplementation((frame) => {
      if (frame.type === "list_computer_use_apps") held.push(frame);
      else originalSend(frame);
    });
    const deliver = (frame: HostFrame) => (fake as unknown as { deliver: (frame: HostFrame) => void }).deliver(frame);
    await new Promise((resolve) => setTimeout(resolve, 10));
    const wrap = (show: boolean) => createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: show ? createElement(ComputerUseAppsSection, { threadId }) : null,
    });
    const { container, root } = renderWithClient(null, wrap(true));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(held).toHaveLength(1);
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();
    await act(async () => { root.render(wrap(false)); });
    expect(container.querySelector('[data-computer-use-apps-section]')).toBeNull();
    await act(async () => { root.render(wrap(true)); await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(held).toHaveLength(2);
    expect(held[0]!.reqId).not.toBe(held[1]!.reqId);
    const answer = (index: number, app: string) => deliver({ type: "command_result", reqId: held[index]!.reqId,
      ok: true, value: { computerUseApps: { threadId, apps: [{ app }] } } });
    if (order === "old-first") {
      await act(async () => { answer(0, "Stale"); });
      expect(container.textContent).not.toContain("Stale");
      expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();
      await act(async () => { answer(1, "Current"); });
    } else {
      await act(async () => { answer(1, "Current"); });
      await act(async () => { answer(0, "Stale"); });
    }
    expect(container.textContent).toContain("Current");
    expect(container.textContent).not.toContain("Stale");
    expect(container.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
  });

  it("ignores status from an unsubscribed capability generation", async () => {
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const send = vi.spyOn(fake, "send");
    await new Promise((resolve) => setTimeout(resolve, 10));
    const wrap = (show: boolean) => createElement(HostProvider, {
      value: { client, now: () => new Date(), desktop: false, build: null },
      children: show ? createElement(ComputerUseAppsSection, { threadId }) : null,
    });
    const { container, root } = renderWithClient(null, wrap(true));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(container.textContent).toContain("No apps always allowed");
    await act(async () => { root.render(wrap(false)); });
    await act(async () => { root.render(wrap(true)); await new Promise((resolve) => setTimeout(resolve, 20)); });
    const subscriptions = send.mock.calls.map(([frame]) => frame)
      .filter((frame) => frame.type === "subscribe_host_status");
    expect(subscriptions).toHaveLength(2);
    expect(subscriptions[0]!.subId).not.toBe(subscriptions[1]!.subId);
    expect(container.textContent).toContain("No apps always allowed");
    await act(async () => {
      (fake as unknown as { deliver: (frame: HostFrame) => void }).deliver({
        type: "host_status", subId: subscriptions[0]!.subId, computerUseApps: false,
      } as HostFrame);
    });
    expect(container.textContent).toContain("No apps always allowed");
  });

  it("settles a held current host read as an error after the client timeout", async () => {
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    client.commandTimeoutMs = 100;
    cleanups.push(() => client.close());
    const originalSend = fake.send.bind(fake);
    const held: ClientFrame[] = [];
    vi.spyOn(fake, "send").mockImplementation((frame) => {
      if (frame.type === "list_computer_use_apps") held.push(frame);
      else originalSend(frame);
    });
    await new Promise((resolve) => setTimeout(resolve, 10));
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId }));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(held).toHaveLength(1);
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 120)); });
    expect(container.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("No answer from the host yet");
  });

  it("clears on unknown capability, reloads on true, and hides on false", async () => {
    const { client, command, setCapability } = makeMockClient(true);
    const old = deferred<CommandResult>();
    const current = deferred<CommandResult>();
    command.mockImplementationOnce(() => old.promise).mockImplementationOnce(() => current.promise);
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    expect(command).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();
    act(() => setCapability(null));
    expect(container.querySelector('[data-computer-use-apps-section]')).toBeNull();
    await act(async () => { old.resolve({ type: "command_result", reqId: "old", ok: true,
      value: { computerUseApps: { threadId: "t-1", apps: [{ app: "Old" }] } } }); await old.promise; });
    act(() => setCapability(true));
    expect(command).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[aria-label="Loading approved apps"]')).not.toBeNull();
    await act(async () => { current.resolve({ type: "command_result", reqId: "current", ok: true,
      value: { computerUseApps: { threadId: "t-1", apps: [{ app: "Current" }] } } }); await current.promise; });
    expect(container.textContent).toContain("Current");
    expect(container.textContent).not.toContain("Old");
    act(() => setCapability(false));
    expect(container.querySelector('[data-computer-use-apps-section]')).toBeNull();
  });

  it.each(["wrong-thread", "malformed"])("shows an error for a %s current answer", async (kind) => {
    const { client, command } = makeMockClient(true);
    command.mockResolvedValueOnce({ type: "command_result", reqId: "bad-reply", ok: true,
      value: { computerUseApps: kind === "wrong-thread"
        ? { threadId: "other-thread", apps: [{ app: "Stale" }] }
        : { threadId: "t-1", apps: [{ app: "" }] } } });
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
    const { container } = renderWithClient(client, createElement(ComputerUseAppsSection, { threadId: "t-1" }));
    await act(async () => {});
    expect(command).toHaveBeenCalledTimes(1);
    expect(consoleError).toHaveBeenCalled();
    expect(container.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Could not load approved apps.");
    expect(container.textContent).not.toContain("Stale");
  });

  it("settles across popover to inline and back when the canvas is resized", async () => {
    let width = 600;
    const originalObserver = globalThis.ResizeObserver;
    const observers: TestResizeObserver[] = [];
    class TestResizeObserver {
      targets = new Set<Element>();
      constructor(readonly callback: ResizeObserverCallback) { observers.push(this); }
      observe(target: Element) { this.targets.add(target); }
      unobserve(target: Element) { this.targets.delete(target); }
      disconnect() { this.targets.clear(); }
    }
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: TestResizeObserver });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get() {
      return this.hasAttribute("data-chat-canvas") ? width : 0;
    } });
    Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get() {
      return this.hasAttribute("data-chat-canvas") ? 800 : 0;
    } });
    cleanups.push(() => {
      Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
      Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
      Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: originalObserver });
    });
    const computed = window.getComputedStyle.bind(window);
    vi.spyOn(window, "getComputedStyle").mockImplementation((element, pseudo) => {
      const style = computed(element, pseudo);
      if (element.classList.contains("pointer-events-none") && element.classList.contains("invisible")) {
        Object.defineProperties(style, { paddingLeft: { value: "48px" }, width: { value: "768px" }, minWidth: { value: "640px" } });
      }
      return style;
    });
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, media: "", onchange: null,
        addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) });
    }
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await new Promise((resolve) => setTimeout(resolve, 10));
    const card = { ...(thread_card__example as unknown as ThreadCard), id: threadId, projectId: null };
    const { container } = renderWithClient(client, createElement(V1StartedThreadDetailsProvider, null,
      createElement(V1ThreadDetailsPopover, { threadId, card, cards: { [threadId]: card } }),
      createElement(V1StartedThreadCanvas, { threadId, card, cards: { [threadId]: card } }, createElement("div", null, "body"))));
    const settle = async () => { await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)); }); };
    const toggle = () => container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    await act(async () => { toggle().click(); });
    await settle();
    expect(document.querySelector('[data-thread-details-panel="popover"]')?.textContent).toContain("No apps always allowed");
    const canvas = container.querySelector<HTMLElement>('[data-chat-canvas]')!;
    const changeWidth = async (next: number) => {
      width = next;
      await act(async () => {
        for (const observer of observers) if (observer.targets.has(canvas)) {
          observer.callback([{ target: canvas, contentRect: { width, height: 800 } } as ResizeObserverEntry], observer as unknown as ResizeObserver);
        }
      });
      await settle();
    };
    await changeWidth(1200);
    if (!document.querySelector('[data-thread-details-panel="inline"]')) await act(async () => { toggle().click(); });
    await settle();
    expect(document.querySelector('[data-thread-details-panel="inline"]')?.textContent).toContain("No apps always allowed");
    await changeWidth(600);
    if (!document.querySelector('[data-thread-details-panel="popover"]')) await act(async () => { toggle().click(); });
    await settle();
    expect(document.querySelector('[data-thread-details-panel="popover"]')?.textContent).toContain("No apps always allowed");
  });

  it.each([false, true])("navigates App through Settings back to the same thread (StrictMode=%s)", async (strict) => {
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({
        matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {},
        addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false,
      }) });
    }
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const send = vi.spyOn(fake, "send");
    const lifecycle: string[] = [];
    const settled: Array<{ reqId: string; ok: boolean }> = [];
    const originalCommand = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation((body, id) => {
      const promise = id === undefined ? originalCommand(body) : originalCommand(body, id);
      if (body.type === "list_computer_use_apps") void promise.then((result) => settled.push({ reqId: result.reqId, ok: result.ok }));
      return promise;
    });
    const originalWatch = client.watchComputerUseAppsCapability.bind(client);
    vi.spyOn(client, "watchComputerUseAppsCapability").mockImplementation((callback) => {
      const generation = lifecycle.filter((event) => event.startsWith("setup")).length + 1;
      lifecycle.push(`setup:${generation}`);
      const stop = originalWatch((value) => { lifecycle.push(`capability:${generation}:${value}`); callback(value); });
      return () => { lifecycle.push(`cleanup:${generation}`); stop(); };
    });
    await new Promise((resolve) => setTimeout(resolve, 30));
    const ui = new UiStore({ mode: "threads", threadId }, null);
    const app = createElement(App, { ui, scene: null });
    const { container } = renderWithClient(client, strict ? createElement(StrictMode, null, app) : app);
    const settle = async () => { await act(async () => { await new Promise((resolve) => setTimeout(resolve, 80)); }); };
    const reads = () => send.mock.calls.map(([frame]) => frame).filter((frame) => frame.type === "list_computer_use_apps");
    type Fiber = { type: unknown; return: Fiber | null; memoizedState: Hook | null };
    type Hook = { memoizedState: unknown; next: Hook | null };
    const trace: unknown[] = [];
    const capture = (phase: string) => {
      const section = document.querySelector('[data-computer-use-apps-section]');
      const key = section && Object.keys(section).find((name) => name.startsWith("__reactFiber$"));
      let fiber = key ? (section as unknown as Record<string, Fiber>)[key] : null;
      while (fiber && fiber.type !== ComputerUseAppsSection) fiber = fiber.return;
      const capability = fiber?.memoizedState?.memoizedState;
      const scoped = fiber?.memoizedState?.next?.memoizedState;
      let refHook = fiber?.memoizedState?.next?.next?.next ?? null;
      const guardInputs: unknown[] = [];
      for (let i = 0; i < 4 && refHook; i += 1, refHook = refHook.next) {
        guardInputs.push((refHook.memoizedState as { current?: unknown })?.current);
      }
      const panel = section?.closest('[data-thread-details-panel]');
      trace.push({ phase, connection: client.getSnapshot().connection, capability, scoped,
        guardInputs: { mounted: guardInputs[0], thread: guardInputs[1], capability: guardInputs[2], sequence: guardInputs[3] },
        panel: panel?.getAttribute("data-thread-details-panel"), density: panel?.getAttribute("data-density"),
        requests: reads().map((request) => ({ reqId: request.reqId, settled: settled.find((result) => result.reqId === request.reqId) ?? null })),
        subscriptions: send.mock.calls.map(([frame]) => frame).filter((frame) => frame.type === "subscribe_host_status").map((frame) => frame.subId),
        lifecycle: [...lifecycle] });
      return { capability, scoped };
    };
    await settle();
    let toggle = container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]');
    expect(toggle).not.toBeNull();
    await act(async () => { toggle!.click(); });
    await settle();
    expect(document.body.textContent).toContain("No apps always allowed in this conversation.");
    expect(capture("thread-before-settings").scoped).toMatchObject({ threadId, status: "ready", apps: [] });
    const before = reads().length;
    expect(before).toBeGreaterThan(0);
    expect(client.getSnapshot().connection).toBe("open");
    await act(async () => { ui.set({ mode: "settings", settingsPath: "/settings/general" }); });
    await settle();
    expect(container.querySelector('[data-started-thread-canvas]')).toBeNull();
    capture("settings");
    expect(lifecycle.some((event) => event.startsWith("cleanup:"))).toBe(true);
    await act(async () => { ui.set({ mode: "threads", threadId }); });
    await settle();
    toggle = container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]');
    expect(toggle).not.toBeNull();
    if (!document.body.textContent?.includes("No apps always allowed in this conversation.")) {
      await act(async () => { toggle!.click(); });
      await settle();
    }
    expect(client.getSnapshot().connection).toBe("open");
    expect(reads().length).toBeGreaterThan(before);
    expect(document.body.querySelector('[aria-label="Loading approved apps"]')).toBeNull();
    expect(document.body.textContent).toContain("No apps always allowed in this conversation.");
    expect(lifecycle.filter((event) => event.includes(":true")).length).toBeGreaterThanOrEqual(2);
    expect(capture("thread-after-settings").scoped).toMatchObject({ threadId, status: "ready", apps: [] });
    console.info("approved-apps App trace", JSON.stringify({ strict, trace }));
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
