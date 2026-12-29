// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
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
  resetView();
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

function render(store: BotWaitsStorePort, overrides: Partial<ActiveWaitsPanelProps> = {}) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<ActiveWaitsPanel {...props(store, overrides)} />));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

async function show(...args: Parameters<typeof render>) {
  const host = render(...args);
  await flush();
  return host;
}

function click(host: HTMLElement, selector: string) {
  return act(async () => {
    host.querySelector<HTMLButtonElement>(selector)?.click();
  });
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

function listed(...waits: BotWaitItem[]): BotWaitsListResult {
  return { ok: true, waits, pendingWakes: [] };
}

function deployWait() {
  return wait({ workerThreadId: "thr_worker_1", label: "Wait for deploy green" });
}

function store(
  list: () => Promise<BotWaitsListResult>,
  cancel: BotWaitsStorePort["cancelWait"] = async () => ({ ok: true, waitId: "wait_01", cancelled: true }),
) {
  return { listWaits: vi.fn(list), cancelWait: vi.fn(cancel) } satisfies BotWaitsStorePort;
}

function props(store: BotWaitsStorePort, overrides: Partial<ActiveWaitsPanelProps>): ActiveWaitsPanelProps {
  return { store, botId: "goat", connection: "open", now: NOW, variant: "panel", ...overrides };
}

function failure(code: CommandError["code"], reason: string, message: string) {
  return commandResult(false, { error: { code, reason, message, retryable: false } });
}

function commandResult(ok: boolean, extra: { value?: CommandValue; error?: CommandError } = {}): CommandResult {
  return { type: "command_result", reqId: "req-1", ok, ...extra };
}

describe("ActiveWaitsPanel", () => {
  it("renders an active wait with its kind, target, label, expiry, worker link and last error", async () => {
    const onOpenThread = vi.fn();
    const secretUrl = "https://user:secret@status.example.com/deploy?token=abc#frag";
    const fake = store(async () => listed({ ...deployWait(), target: secretUrl, lastError: "timeout contacting host" }));
    const host = await show(fake, { onOpenThread });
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
    const host = await show(store(async () => listed(wait({ kind: "file_exists", target: path }))));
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
    const host = await show(store(async () => listed(wait({ kind: "custom_kind" }))));
    const row = host.querySelector("[data-wait-row='wait_01']");
    expect(row?.querySelector("[data-wait-kind-label]")?.textContent).toBe("Condition");
    expect(row?.textContent).not.toContain("custom_kind");
    expect(row?.querySelector("[data-wait-icon]")?.getAttribute("data-wait-icon")).toBe("unknown");
  });

  it("renders pending wakes with count, reason, attempts, target and fired time", async () => {
    const host = await show(store(async () => ({ ok: true, waits: [], pendingWakes: [wake()] })));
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
    const cancel = Promise.withResolvers<BotWaitsCancelResult>();
    const fake = store(
      async () => listed(deployWait(), wait({ waitId: "wait_keep", label: "Keep me" })),
      () => cancel.promise,
    );
    const host = await show(fake);
    const button = host.querySelector<HTMLButtonElement>("[data-wait-row='wait_01'] [data-wait-cancel]");
    await act(async () => button?.click());
    expect(button?.disabled).toBe(true);
    expect(button?.textContent).toBe("Cancelling...");
    expect(button?.getAttribute("data-waits-cancelling")).toBe("true");
    await act(async () => {
      cancel.resolve({ ok: true, waitId: "wait_01", cancelled: true });
      await Promise.resolve();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_01']")).toBeNull();
    expect(host.querySelector("[data-wait-row='wait_keep']")).not.toBeNull();
    expect(fake.cancelWait).toHaveBeenCalledWith("wait_01");
  });

  it("keeps the row and shows the cancel error when cancel fails", async () => {
    const fake = store(
      async () => listed(deployWait()),
      () => Promise.resolve({ ok: false, kind: "error", message: "busy" }),
    );
    const host = await show(fake);
    await click(host, "[data-wait-cancel]");
    await flush();
    expect(host.querySelector("[data-wait-row='wait_01']")).not.toBeNull();
    expect(host.querySelector<HTMLButtonElement>("[data-wait-cancel]")?.disabled).toBe(false);
    expect(host.querySelector("[data-wait-cancel-error]")?.textContent).toBe("Could not cancel wait: busy");
  });

  it("collapses a clean empty inspector and shows the empty state for a panel", async () => {
    const empty = store(async () => listed());
    const inspector = await show(empty, { variant: "inspector" });
    expect(inspector.querySelector("[data-active-waits]")).toBeNull();

    resetView();
    const panel = await show(empty);
    expect(panel.querySelector("[data-waits-empty]")?.textContent).toBe("No active waits for this bot.");
    expect(panel.querySelector("[data-active-waits]")?.getAttribute("data-variant")).toBe("panel");

    resetView();
    const forced = await show(empty, { variant: "inspector", collapseWhenEmpty: false });
    expect(forced.querySelector("[data-waits-empty]")?.textContent).toBe("No active waits for this bot.");
  });

  it("shows loading, offline, unavailable, and error with retry", async () => {
    const list = Promise.withResolvers<BotWaitsListResult>();
    const loading = render(store(() => list.promise));
    expect(loading.querySelector("[data-waits-loading]")?.getAttribute("aria-label")).toBe("Loading active waits...");
    await act(async () => list.resolve(listed()));
    await flush();

    resetView();
    const offlineStore = store(async () => listed());
    const offline = await show(offlineStore, { connection: "offline" });
    expect(offline.querySelector("[data-waits-offline]")?.textContent).toBe("Reconnect to inspect active waits.");
    expect(offlineStore.listWaits).not.toHaveBeenCalled();
    expect(offline.querySelector<HTMLButtonElement>("[data-waits-refresh]")?.disabled).toBe(true);

    resetView();
    const unavailableStore = () => store(async () => ({ ok: false, kind: "unavailable" }));
    const unavailable = await show(unavailableStore());
    expect(unavailable.querySelector("[data-waits-unavailable]")?.textContent).toBe("Active waits are not available on this host.");
    // The inspector lists what exists: no section for waits this host cannot have.
    resetView();
    const inspector = await show(unavailableStore(), { variant: "inspector" });
    expect(inspector.querySelector("[data-active-waits]")).toBeNull();

    resetView();
    const retrying = store(async () => listed(wait({ label: "Wait for deploy green" })));
    retrying.listWaits.mockResolvedValueOnce({ ok: false, kind: "error", message: "boom" });
    const errored = await show(retrying);
    expect(errored.querySelector("[data-waits-error]")?.textContent).toBe("Could not load active waits.");
    expect(errored.querySelector("[data-waits-error-reason]")?.textContent).toBe("boom");
    await click(errored, "[data-waits-retry]");
    await flush();
    expect(errored.querySelector("[data-wait-row='wait_01']")).not.toBeNull();
    expect(retrying.listWaits.mock.calls.length).toBe(2);
  });

  it("refreshes from the header button", async () => {
    const fake = store(async () => listed(wait({ label: "Wait for deploy green" })));
    const host = await show(fake);
    await click(host, "[data-waits-refresh]");
    await flush();
    expect(fake.listWaits).toHaveBeenCalledTimes(2);
    expect(host.querySelector("[data-waits-refresh]")?.getAttribute("aria-label")).toBe("Refresh");
  });

  it("does not list every bot when this card has no bot id", async () => {
    const fake = store(async () => listed(wait({ label: "Other bot" })));
    const host = await show(fake, { botId: null, variant: "inspector" });
    expect(fake.listWaits).not.toHaveBeenCalled();
    expect(host.querySelector("[data-active-waits]")).toBeNull();
  });

  it("drops stale listWaits results that resolve after a wait is cancelled", async () => {
    const item = wait({ waitId: "wait_race", label: "Deploy check" });
    const refresh = Promise.withResolvers<BotWaitsListResult>();
    const fake = store(() => refresh.promise, async (waitId) => ({ ok: true, waitId, cancelled: true }));
    fake.listWaits.mockResolvedValueOnce(listed(item));
    const host = await show(fake);
    expect(host.querySelector("[data-wait-row='wait_race']")).not.toBeNull();

    // Start an in-flight refresh BEFORE cancelling, then cancel, then resolve the stale refresh with the old row.
    await click(host, "[data-waits-refresh]");
    expect(fake.listWaits.mock.calls.length).toBe(2);
    await click(host, "[data-wait-row='wait_race'] [data-wait-cancel]");
    await flush();
    expect(host.querySelector("[data-wait-row='wait_race']")).toBeNull();

    await act(async () => {
      refresh.resolve(listed(item));
      await Promise.resolve();
    });
    await flush();
    expect(host.querySelector("[data-wait-row='wait_race']")).toBeNull();
  });

  it("loads cleanly under React StrictMode and preserves rows when going offline", async () => {
    const item = wait({ waitId: "wait_strict", label: "CI build" });
    const fake = store(async () => listed(item));
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const renderStrict = async (connection: ActiveWaitsPanelProps["connection"]) => {
      await act(async () => {
        root.render(<StrictMode><ActiveWaitsPanel {...props(fake, { connection })} /></StrictMode>);
      });
      await flush();
    };
    await renderStrict("open");
    expect(host.querySelector("[data-wait-row='wait_strict']")).not.toBeNull();

    await renderStrict("offline");
    expect(host.querySelector("[data-wait-row='wait_strict']")).not.toBeNull();
    expect(host.querySelector("[data-waits-offline]")).not.toBeNull();
    await act(async () => root.unmount());
    host.remove();
  });
});

describe("createHostBotWaitsStore", () => {
  it("lists and cancels through the host command, and classifies disconnects and unsupported frames", async () => {
    const calls: CommandResult[] = [];
    const command = vi.fn((_body: { type: string }) => {
      const next = calls.shift();
      if (!next) throw new Error("missing command result");
      return Promise.resolve(next);
    });
    const client: BotWaitsHostPort = { getSnapshot: () => ({ connection: "open" }), command };
    const adapter = createHostBotWaitsStore(client);
    const good = wait();
    const malformed = { botWaits: { waits: [good, { waitId: "bad" }], pendingWakes: [wake()] } } as CommandValue;
    calls.push(commandResult(true, { value: malformed }));
    const result = await adapter.listWaits("goat");
    expect(command).toHaveBeenCalledWith({ type: "list_bot_waits", botId: "goat" });
    expect(result).toEqual({ ok: true, waits: [good], pendingWakes: [wake()] });

    calls.push(commandResult(true, { value: { botWaits: { waits: [], pendingWakes: [] } } }));
    calls.push(commandResult(true, { value: { botWaits: { waits: [], pendingWakes: [] } } }));
    await adapter.listWaits("  ");
    expect(command).toHaveBeenLastCalledWith({ type: "list_bot_waits" });
    await adapter.listWaits();
    expect(command).toHaveBeenLastCalledWith({ type: "list_bot_waits" });

    calls.push(failure("invalid_request", "bad_frame", "unknown command"));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "unavailable", message: "unknown command" });

    calls.push(failure("unavailable", "not_connected", "socket closed"));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "disconnected" });

    calls.push(failure("internal", "internal", "disk full"));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "error", message: "disk full" });

    calls.push(commandResult(true, { value: {} }));
    await expect(adapter.listWaits("goat")).resolves.toEqual({ ok: false, kind: "error" });

    calls.push(commandResult(true, { value: { botWaitCancelled: { waitId: "wait_01", cancelled: true } } }));
    await expect(adapter.cancelWait(" wait_01 ")).resolves.toEqual({ ok: true, waitId: "wait_01", cancelled: true });
    expect(command).toHaveBeenLastCalledWith({ type: "cancel_bot_wait", waitId: "wait_01" });

    calls.push(failure("not_found", "not_found", "wait not found"));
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
