// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotPendingWakeItem, BotWaitItem, CommandError, CommandValue } from "@goat2/contracts-rs";
import type { CommandResult } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { shortTime } from "../../lib/format.ts";
import {
  createHostBotWaitsStore,
  sanitizeWaitTarget,
  truncateWaitTarget,
  WAIT_TARGET_DISPLAY_LIMIT,
  type BotWaitsCancelResult,
  type BotWaitsHostPort,
  type BotWaitsListResult,
  type BotWaitsStorePort,
} from "./activeWaitsClient.ts";
import { ActiveWaitsPanel, type ActiveWaitsPanelProps } from "./ActiveWaitsPanel.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function render(props: ActiveWaitsPanelProps) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root: Root = createRoot(host);
  const rerender = (next: ActiveWaitsPanelProps) => {
    act(() => {
      root.render(createElement(ActiveWaitsPanel, next));
    });
  };
  rerender(props);
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { host, rerender };
}

function resetView() {
  const done = cleanup;
  cleanup = null;
  done?.();
}


const NOW = () => new Date("2026-12-18T09:30:00.000Z");

function wait(patch: Partial<BotWaitItem> = {}): BotWaitItem {
  return {
    waitId: "wait_01",
    botId: "goat",
    threadId: "thr_bot_main",
    kind: "url_contains",
    target: "https://status.example.com/deploy",
    state: "watching",
    createdAt: "2026-12-18T09:00:00.000Z",
    expiresAt: "2026-12-18T10:00:00.000Z",
    nextPollAt: "2026-12-18T09:31:00.000Z",
    ...patch,
  };
}

function wake(patch: Partial<BotPendingWakeItem> = {}): BotPendingWakeItem {
  return {
    waitId: "wait_02",
    botId: "goat",
    threadId: "thr_bot_main",
    kind: "file_exists",
    reason: "matched",
    target: "/tmp/build.done",
    label: "Build artifact",
    firedAt: "2026-12-18T09:02:00.000Z",
    attempts: 2,
    ...patch,
  };
}

function store(list: () => Promise<BotWaitsListResult>, cancel?: (waitId: string) => Promise<BotWaitsCancelResult>): BotWaitsStorePort {
  const cancelWait = cancel ?? ((): Promise<BotWaitsCancelResult> => Promise.resolve({ ok: true, waitId: "wait_01", cancelled: true }));
  return {
    listWaits: vi.fn(list),
    cancelWait: vi.fn(cancelWait),
  };
}

function props(partial: Partial<ActiveWaitsPanelProps> & Pick<ActiveWaitsPanelProps, "store">): ActiveWaitsPanelProps {
  return {
    botId: "goat",
    connection: "open",
    now: NOW,
    variant: "panel",
    ...partial,
  };
}

function commandError(patch: Pick<CommandError, "code" | "reason" | "message">): CommandError {
  return { ...patch, retryable: false };
}

function commandResult(ok: boolean, extra: { value?: CommandValue; error?: CommandError } = {}): CommandResult {
  return { type: "command_result", reqId: "req-1", ok, ...extra };
}

describe("ActiveWaitsPanel", () => {
  it("renders an active wait with its kind, target, label, expiry, worker link and last error", async () => {
    const onOpenThread = vi.fn();
    const secretUrl = "https://user:secret@status.example.com/deploy?token=abc#frag";
    const { host } = render(props({
      store: store(() => Promise.resolve({
        ok: true,
        waits: [wait({ target: secretUrl, workerThreadId: "thr_worker_1", label: "Wait for deploy green", lastError: "timeout contacting host" })],
        pendingWakes: [],
      })),
      onOpenThread,
    }));
    await flush();
    const row = host.querySelector("[data-wait-row='wait_01']");
    expect(row).not.toBeNull();
    expect(row?.querySelector("[data-wait-kind-label]")?.textContent).toBe("URL contains text");
    expect(row?.textContent).not.toContain("url_contains");
    expect(row?.querySelector("[data-wait-icon]")?.getAttribute("data-wait-icon")).toBe("url_contains");
    expect(row?.querySelector("[data-wait-icon]")?.getAttribute("stroke-width")).toBe("1.75");
    expect(row?.querySelector("[data-wait-label]")?.textContent).toBe("Wait for deploy green");
    const target = row?.querySelector("[data-wait-target]");
    expect(target?.textContent).toBe("https://status.example.com/deploy");
    expect(target?.getAttribute("data-wait-target-full")).toBe("https://status.example.com/deploy");
    expect(target?.textContent).not.toContain("secret");
    expect(target?.textContent).not.toContain("token");
    expect(target?.hasAttribute("title")).toBe(false);
    expect(row?.querySelector("[data-wait-expiry]")?.textContent).toContain(shortTime("2026-12-18T10:00:00.000Z", NOW()));
    expect(row?.querySelector("[data-wait-expiry]")?.className).toContain("bh-tabular");
    expect(row?.querySelector("[data-wait-next]")?.textContent).toContain("Next check");
    expect(row?.querySelector("[data-wait-source='worker']")?.textContent).toBe("Worker thread");
    expect(row?.querySelector("[data-wait-error]")?.textContent).toContain("Last check error:");
    expect(row?.querySelector("[data-wait-error]")?.textContent).toContain("timeout contacting host");
    act(() => row?.querySelector<HTMLButtonElement>("[data-wait-source='worker']")?.click());
    expect(onOpenThread).toHaveBeenCalledWith("thr_worker_1");
  });

  it("truncates a long target and exposes the full sanitized value as a description", async () => {
    const path = "/Users/jun/work/" + "directory/".repeat(12) + "artifact.log";
    const { host } = render(props({
      store: store(() => Promise.resolve({ ok: true, waits: [wait({ kind: "file_exists", target: path })], pendingWakes: [] })),
    }));
    await flush();
    const target = host.querySelector("[data-wait-target]");
    const full = sanitizeWaitTarget("file_exists", path);
    expect(full.length).toBeGreaterThan(WAIT_TARGET_DISPLAY_LIMIT);
    expect(target?.getAttribute("data-wait-target-full")).toBe(full);
    expect(target?.textContent).toBe(truncateWaitTarget(full));
    expect(target?.textContent).toContain("…");
    expect(target?.getAttribute("aria-description")).toBe(full);
    expect(target?.hasAttribute("title")).toBe(false);
    expect(host.querySelector("[data-wait-source='bot']")?.textContent).toBe("Bot session");
    expect(host.querySelector("[data-wait-kind-label]")?.textContent).toBe("File appears");
  });

  it("labels an unknown kind without showing the raw code", async () => {
    const { host } = render(props({
      store: store(() => Promise.resolve({ ok: true, waits: [wait({ kind: "custom_kind" })], pendingWakes: [] })),
    }));
    await flush();
    const row = host.querySelector("[data-wait-row='wait_01']");
    expect(row?.querySelector("[data-wait-kind-label]")?.textContent).toBe("Condition");
    expect(row?.textContent).not.toContain("custom_kind");
    expect(row?.querySelector("[data-wait-icon]")?.getAttribute("data-wait-icon")).toBe("unknown");
  });

  it("renders pending wakes with count, reason, attempts, target and fired time", async () => {
    const { host } = render(props({
      store: store(() => Promise.resolve({ ok: true, waits: [], pendingWakes: [wake()] })),
    }));
    await flush();
    expect(host.querySelector("[data-pending-wakes]")?.textContent).toContain("Pending wakes (1)");
    const row = host.querySelector("[data-pending-wake='wait_02']");
    expect(row?.querySelector("[data-pending-kind]")?.textContent).toBe("File appears");
    expect(row?.querySelector("[data-pending-label]")?.textContent).toBe("Build artifact");
    expect(row?.querySelector("[data-pending-reason]")?.textContent).toBe("matched");
    expect(row?.querySelector("[data-pending-attempts]")?.textContent).toBe("Attempt 2");
    expect(row?.querySelector("[data-wait-target]")?.textContent).toBe("/tmp/build.done");
    expect(row?.querySelector("[data-pending-fired]")?.textContent).toContain(shortTime("2026-12-18T09:02:00.000Z", NOW()));
  });

  it("shows Cancelling and removes the row when cancel succeeds", async () => {
    let resolveCancel: (result: BotWaitsCancelResult) => void = () => undefined;
    const fake = store(
      () => Promise.resolve({ ok: true, waits: [wait({ workerThreadId: "thr_worker_1", label: "Wait for deploy green" }), wait({ waitId: "wait_keep", label: "Keep me" })], pendingWakes: [] }),
      () => new Promise((resolve) => {
        resolveCancel = resolve;
      }),
    );
    const { host } = render(props({ store: fake }));
    await flush();
    const button = host.querySelector<HTMLButtonElement>("[data-wait-row='wait_01'] [data-wait-cancel]");
    await act(async () => {
      button?.click();
    });
    expect(button?.disabled).toBe(true);
    expect(button?.textContent).toBe("Cancelling...");
    expect(button?.getAttribute("data-waits-cancelling")).toBe("true");
    await act(async () => {
      resolveCancel({ ok: true, waitId: "wait_01", cancelled: true });
      await Promise.resolve();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_01']")).toBeNull();
    expect(host.querySelector("[data-wait-row='wait_keep']")).not.toBeNull();
    expect(fake.cancelWait).toHaveBeenCalledWith("wait_01");
  });

  it("keeps the row and shows the cancel error when cancel fails", async () => {
    const fake = store(
      () => Promise.resolve({ ok: true, waits: [wait({ workerThreadId: "thr_worker_1", label: "Wait for deploy green" })], pendingWakes: [] }),
      () => Promise.resolve({ ok: false, kind: "error", message: "busy" }),
    );
    const { host } = render(props({ store: fake }));
    await flush();
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-wait-cancel]")?.click();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_01']")).not.toBeNull();
    expect(host.querySelector<HTMLButtonElement>("[data-wait-cancel]")?.disabled).toBe(false);
    expect(host.querySelector("[data-wait-cancel-error]")?.textContent).toBe("Could not cancel wait: busy");
  });

  it("collapses a clean empty inspector and shows the empty state for a panel", async () => {
    const empty = store(() => Promise.resolve({ ok: true, waits: [], pendingWakes: [] }));
    const inspector = render(props({ store: empty, variant: "inspector" }));
    await flush();
    expect(inspector.host.querySelector("[data-active-waits]")).toBeNull();

    resetView();
    const panel = render(props({ store: empty, variant: "panel" }));
    await flush();
    expect(panel.host.querySelector("[data-waits-empty]")?.textContent).toBe("No active waits for this bot.");
    expect(panel.host.querySelector("[data-active-waits]")?.getAttribute("data-variant")).toBe("panel");

    resetView();
    const forced = render(props({ store: empty, variant: "inspector", collapseWhenEmpty: false }));
    await flush();
    expect(forced.host.querySelector("[data-waits-empty]")?.textContent).toBe("No active waits for this bot.");
  });

  it("shows loading, offline, unavailable, and error with retry", async () => {
    let resolveList: (result: BotWaitsListResult) => void = () => undefined;
    const loadingStore = store(() => new Promise((resolve) => {
      resolveList = resolve;
    }));
    const loading = render(props({ store: loadingStore }));
    expect(loading.host.querySelector("[data-waits-loading]")?.getAttribute("aria-label")).toBe("Loading active waits...");
    await act(async () => {
      resolveList({ ok: true, waits: [], pendingWakes: [] });
    });
    await flush();

    resetView();
    const offlineStore = store(() => Promise.resolve({ ok: true, waits: [], pendingWakes: [] }));
    const offline = render(props({ store: offlineStore, connection: "offline" }));
    await flush();
    expect(offline.host.querySelector("[data-waits-offline]")?.textContent).toBe("Reconnect to inspect active waits.");
    expect(offlineStore.listWaits).not.toHaveBeenCalled();
    expect(offline.host.querySelector<HTMLButtonElement>("[data-waits-refresh]")?.disabled).toBe(true);

    resetView();
    const unavailable = render(props({
      store: store(() => Promise.resolve({ ok: false, kind: "unavailable" })),
    }));
    await flush();
    expect(unavailable.host.querySelector("[data-waits-unavailable]")?.textContent).toBe("Active waits are not available on this host.");
    // The inspector lists what exists: no section for waits this host cannot have.
    resetView();
    const inspector = render(props({
      store: store(() => Promise.resolve({ ok: false, kind: "unavailable" })),
      variant: "inspector",
    }));
    await flush();
    expect(inspector.host.querySelector("[data-active-waits]")).toBeNull();

    resetView();
    let calls = 0;
    const retrying = store(() => {
      calls += 1;
      if (calls === 1) return Promise.resolve({ ok: false, kind: "error", message: "boom" });
      return Promise.resolve({ ok: true, waits: [wait({ label: "Wait for deploy green" })], pendingWakes: [] });
    });
    const errored = render(props({ store: retrying }));
    await flush();
    expect(errored.host.querySelector("[data-waits-error]")?.textContent).toBe("Could not load active waits.");
    expect(errored.host.querySelector("[data-waits-error-reason]")?.textContent).toBe("boom");
    await act(async () => {
      errored.host.querySelector<HTMLButtonElement>("[data-waits-retry]")?.click();
    });
    await flush();
    expect(errored.host.querySelector("[data-wait-row='wait_01']")).not.toBeNull();
    expect(calls).toBe(2);
  });

  it("refreshes from the header button", async () => {
    const fake = store(() => Promise.resolve({ ok: true, waits: [wait({ label: "Wait for deploy green" })], pendingWakes: [] }));
    const { host } = render(props({ store: fake }));
    await flush();
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-waits-refresh]")?.click();
    });
    await flush();
    expect(fake.listWaits).toHaveBeenCalledTimes(2);
    expect(host.querySelector("[data-waits-refresh]")?.getAttribute("aria-label")).toBe("Refresh");
  });

  it("does not list every bot when this card has no bot id", async () => {
    const fake = store(() => Promise.resolve({ ok: true, waits: [wait({ label: "Other bot" })], pendingWakes: [] }));
    const { host } = render(props({ store: fake, botId: null, variant: "inspector" }));
    await flush();
    expect(fake.listWaits).not.toHaveBeenCalled();
    expect(host.querySelector("[data-active-waits]")).toBeNull();
  });

  it("drops stale listWaits results that resolve after a wait is cancelled", async () => {
    const item = wait({ waitId: "wait_race", label: "Deploy check" });
    let resolveSecondList: ((value: BotWaitsListResult) => void) | null = null;
    let listCalls = 0;
    const fake = store(
      () => {
        listCalls += 1;
        if (listCalls === 1) return Promise.resolve({ ok: true, waits: [item], pendingWakes: [] });
        return new Promise<BotWaitsListResult>((resolve) => {
          resolveSecondList = resolve;
        });
      },
      async (waitId) => ({ ok: true, waitId, cancelled: true }),
    );
    const { host } = render(props({ store: fake, variant: "panel" }));
    await flush();
    expect(host.querySelector("[data-wait-row='wait_race']")).not.toBeNull();

    // Start an in-flight refresh BEFORE cancelling, then cancel, then resolve the stale refresh with the old row.
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-waits-refresh]")?.click();
    });
    expect(listCalls).toBe(2);
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-wait-row='wait_race'] [data-wait-cancel]")?.click();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_race']")).toBeNull();

    await act(async () => {
      resolveSecondList?.({ ok: true, waits: [item], pendingWakes: [] });
      await Promise.resolve();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_race']")).toBeNull();
  });

  it("loads cleanly under React StrictMode and preserves rows when going offline", async () => {
    const item = wait({ waitId: "wait_strict", label: "CI build" });
    const fake = store(() => Promise.resolve({ ok: true, waits: [item], pendingWakes: [] }));
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const p = props({ store: fake, variant: "panel" });
    await act(async () => {
      root.render(
        createElement(StrictMode, null, createElement(ActiveWaitsPanel, p)),
      );
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_strict']")).not.toBeNull();

    await act(async () => {
      root.render(
        createElement(StrictMode, null, createElement(ActiveWaitsPanel, { ...p, connection: "offline" })),
      );
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_strict']")).not.toBeNull();
    expect(host.querySelector("[data-waits-offline]")).not.toBeNull();
    await act(async () => {
      root.unmount();
    });
    host.remove();
  });
});

describe("createHostBotWaitsStore", () => {
  it("lists and cancels through the host command, and classifies disconnects and unsupported frames", async () => {
    const calls: CommandResult[] = [];
    const command = vi.fn((body: { type: string }) => {
      void body;
      const next = calls.shift();
      if (!next) throw new Error("missing command result");
      return Promise.resolve(next);
    });
    const client: BotWaitsHostPort = { getSnapshot: () => ({ connection: "open" }), command };
    const adapter = createHostBotWaitsStore(client);
    const good = wait();
    calls.push(commandResult(true, {
      value: {
        botWaits: {
          waits: [good, { waitId: "bad" }],
          pendingWakes: [wake()],
        },
      } as CommandValue,
    }));
    const listed = await adapter.listWaits("goat");
    expect(command).toHaveBeenCalledWith({ type: "list_bot_waits", botId: "goat" });
    expect(listed).toEqual({ ok: true, waits: [good], pendingWakes: [wake()] });

    calls.push(commandResult(true, { value: { botWaits: { waits: [], pendingWakes: [] } } }));
    calls.push(commandResult(true, { value: { botWaits: { waits: [], pendingWakes: [] } } }));
    await adapter.listWaits("  ");
    expect(command).toHaveBeenLastCalledWith({ type: "list_bot_waits" });
    await adapter.listWaits();
    expect(command).toHaveBeenLastCalledWith({ type: "list_bot_waits" });

    calls.push(commandResult(false, { error: commandError({ code: "invalid_request", reason: "bad_frame", message: "unknown command" }) }));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "unavailable", message: "unknown command" });

    calls.push(commandResult(false, { error: commandError({ code: "unavailable", reason: "not_connected", message: "socket closed" }) }));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "disconnected" });

    calls.push(commandResult(false, { error: commandError({ code: "internal", reason: "internal", message: "disk full" }) }));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "error", message: "disk full" });

    calls.push(commandResult(true, { value: {} }));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "error" });

    calls.push(commandResult(true, { value: { botWaitCancelled: { waitId: "wait_01", cancelled: true } } }));
    await expect(adapter.cancelWait(" wait_01 ")).resolves.toEqual({ ok: true, waitId: "wait_01", cancelled: true });
    expect(command).toHaveBeenLastCalledWith({ type: "cancel_bot_wait", waitId: "wait_01" });

    calls.push(commandResult(false, { error: commandError({ code: "not_found", reason: "not_found", message: "wait not found" }) }));
    await expect(adapter.cancelWait("missing")).resolves.toEqual({ ok: false, kind: "not_found", message: "wait not found" });

    calls.push(commandResult(true, { value: { botWaitCancelled: { waitId: "wait_01", cancelled: false } } }));
    await expect(adapter.cancelWait("wait_01")).resolves.toEqual({ ok: false, kind: "error" });

    const closed = createHostBotWaitsStore({ getSnapshot: () => ({ connection: "connecting" }), command });
    await expect(closed.listWaits("goat")).resolves.toEqual({ ok: false, kind: "disconnected" });
    await expect(createHostBotWaitsStore(null).cancelWait("wait_01")).resolves.toEqual({ ok: false, kind: "disconnected" });
    await expect(adapter.cancelWait("   ")).resolves.toEqual({ ok: false, kind: "error" });
  });

  it("strips secrets from url targets and keeps other targets intact", () => {
    expect(sanitizeWaitTarget("url_contains", "https://user:secret@status.example.com/deploy?token=abc#frag")).toBe("https://status.example.com/deploy");
    expect(sanitizeWaitTarget("url_missing", "http://user:secret@host/path?x=1")).toBe("http://host/path");
    expect(sanitizeWaitTarget("file_exists", "  /tmp/build done  ")).toBe("/tmp/build done");
    expect(sanitizeWaitTarget("file_exists", "/tmp/file\nname")).toBe("/tmp/filename");
  });
});
