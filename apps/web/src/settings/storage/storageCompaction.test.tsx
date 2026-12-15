// @vitest-environment jsdom
// Settings › Storage › Disk usage › Compact storage: the host's compact_storage (host_status.storageCompact).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StorageCompaction, StorageMeasurement } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { SETTINGS_STORAGE_PATH } from "../SettingsMode.tsx";
import { setGoat2Location } from "../../npm-shims/tanstack-react-router.tsx";
import { V1I18n } from "../../i18n.tsx";
import { StorageSettingsScreen } from "../../StorageSettingsScreen.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const hostedOrigin = vi.hoisted(() => ({ value: false }));
vi.mock("../../hosted/hostedRuntime.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../hosted/hostedRuntime.ts")>()),
  isHostedBrowserOrigin: () => hostedOrigin.value,
}));

type Answer = { readonly ok: true; readonly compaction: StorageCompaction } | { readonly ok: false; readonly code: string; readonly message: string };

const MEASURED: StorageMeasurement = { status: "complete", categories: { threads: 4096 }, threads: {}, totalBytes: 4096, recoverableBytes: null };

function totals(patch: Partial<StorageCompaction> = {}): StorageCompaction {
  return {
    dryRun: false, candidates: 3, threadsCompacted: 3, threadsSkipped: 0, threadsFailed: 0, remaining: 0,
    logBytesBefore: 3 * 1024 * 1024, logBytesAfter: 1024 * 1024, blobsPacked: 12, blobBytesPacked: 40_000,
    looseFilesRemoved: 12, looseBytesRemoved: 40_000, packBytes: 9000, ...patch,
  };
}

/** The demo host, plus storage measurement and (when `compactable`) Compact storage with scripted answers; an answer
 * waits until the test releases it, so the in-flight state can be seen. */
class CompactingHost implements Transport {
  private readonly inner: FakeHost;
  private readonly compactable: boolean;
  readonly sent: ClientFrame[] = [];
  answers: Answer[] = [];
  private held: (() => void)[] = [];
  private readonly frames = new Set<(frame: HostFrame) => void>();
  constructor(inner: FakeHost, compactable: boolean) {
    this.inner = inner;
    this.compactable = compactable;
  }
  get state(): ConnectionState { return this.inner.state; }
  private reply(frame: HostFrame) { for (const cb of this.frames) cb(frame); }
  send(frame: ClientFrame): void {
    if (frame.type === "measure_storage") {
      this.sent.push(frame);
      queueMicrotask(() => this.reply({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageMeasurement: MEASURED } }));
      return;
    }
    if (frame.type !== "compact_storage") { this.inner.send(frame); return; }
    this.sent.push(frame);
    const answer = this.answers.shift();
    if (!answer) return;
    const reply: HostFrame = answer.ok
      ? { type: "command_result", reqId: frame.reqId, ok: true, value: { storageCompaction: answer.compaction } }
      : { type: "command_result", reqId: frame.reqId, ok: false, error: { code: answer.code, reason: answer.code, message: answer.message, retryable: true } } as HostFrame;
    this.held.push(() => this.reply(reply));
  }
  release() { const held = this.held; this.held = []; for (const run of held) run(); }
  types() { return this.sent.map((f) => f.type); }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frames.add(cb);
    const stop = this.inner.onFrame((frame) => cb(frame.type === "host_status"
      ? ({ ...frame, storageMeasure: true, ...(this.compactable ? { storageCompact: true } : {}) } as HostFrame)
      : frame));
    return () => { this.frames.delete(cb); stop(); };
  }
  onState(cb: (state: ConnectionState) => void): () => void { return this.inner.onState(cb); }
  close(): void { this.inner.close(); }
}

let cleanup: (() => void) | null = null;

async function flush(ticks = 6) {
  for (let i = 0; i < ticks; i += 1) await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function render(compactable: boolean) {
  const host = new CompactingHost(new FakeHost(demoWorld(), { now: () => "2026-12-16T12:00:00.000Z" }), compactable);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(HostProvider, { value: { client, now: () => new Date("2026-12-16T12:00:00.000Z"), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
      createElement(V1I18n, null, createElement(StorageSettingsScreen, {}))));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  await flush();
  const row = () => container.querySelector("[data-storage-compaction]");
  return { host, container, row, button: () => row()?.querySelector("button") ?? null };
}

beforeEach(() => {
  setGoat2Location({ pathname: SETTINGS_STORAGE_PATH, hash: "", search: {}, state: {} });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
  if (typeof Element.prototype.getAnimations !== "function") Element.prototype.getAnimations = () => [];
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: vi.fn(() => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  hostedOrigin.value = false;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("Settings › Storage › Compact storage (compact_storage)", () => {
  it("runs one pass, shows it running, then the totals, and measures the folders again", async () => {
    const { host, row, button } = await render(true);
    expect(row()?.textContent).toContain("Compact storage");
    expect(row()?.getAttribute("data-storage-compaction-state")).toBe("idle");
    expect(button()?.textContent).toBe("Compact");
    expect(button()?.disabled).toBe(false);
    host.answers.push({ ok: true, compaction: totals({ remaining: 2, threadsSkipped: 1 }) });
    act(() => { button()?.click(); });
    await flush();
    expect(host.types()).toEqual(["compact_storage"]);
    expect(row()?.getAttribute("data-storage-compaction-state")).toBe("compacting");
    expect(row()?.getAttribute("aria-busy")).toBe("true");
    expect(button()?.disabled).toBe(true);
    expect(button()?.textContent).toBe("Compacting…");
    host.release();
    await flush();
    expect(row()?.getAttribute("data-storage-compaction-state")).toBe("compacted");
    expect(button()?.disabled).toBe(false);
    expect(button()?.textContent).toBe("Compact again");
    const text = row()?.textContent ?? "";
    expect(text).toContain("Compacted 3 of 3 idle threads: 12 tool output files packed");
    expect(text).toContain("Left as they were: 1.");
    expect(text).toContain("Not reached yet: 2.");
    // The GOAT folders row measures again so its sizes show what the pass freed.
    expect(host.types()).toEqual(["compact_storage", "measure_storage"]);
  });

  it("says when nothing was idle long enough", async () => {
    const { host, row, button } = await render(true);
    host.answers.push({ ok: true, compaction: totals({ candidates: 0, threadsCompacted: 0 }) });
    act(() => { button()?.click(); });
    host.release();
    await flush();
    expect(row()?.textContent).toContain("nothing to compact");
  });

  it("shows a refusal, keeps the folders as measured, and can run again", async () => {
    const { host, row, button } = await render(true);
    host.answers.push({ ok: false, code: "not_available", message: "storage compaction is already running" });
    act(() => { button()?.click(); });
    host.release();
    await flush();
    expect(row()?.getAttribute("data-storage-compaction-state")).toBe("failed");
    expect(row()?.querySelector("[role=alert]")?.textContent).toBe("storage compaction is already running");
    expect(host.types()).toEqual(["compact_storage"]);
    expect(button()?.disabled).toBe(false);
    host.answers.push({ ok: true, compaction: totals() });
    act(() => { button()?.click(); });
    host.release();
    await flush();
    expect(row()?.querySelector("[role=alert]")).toBeNull();
    expect(row()?.getAttribute("data-storage-compaction-state")).toBe("compacted");
  });

  it("sends one pass for a double click", async () => {
    const { host, button } = await render(true);
    host.answers.push({ ok: true, compaction: totals() });
    act(() => { button()?.click(); button()?.click(); });
    host.release();
    await flush();
    expect(host.types().filter((type) => type === "compact_storage")).toHaveLength(1);
  });

  it("is hidden on a host without Compact storage, which still measures its folders", async () => {
    const { row, container } = await render(false);
    expect(container.querySelector("[data-storage-measurement]")).not.toBeNull();
    expect(row()).toBeNull();
  });

  it("is hidden on the hosted web, whose Pen session the host refuses it on", async () => {
    hostedOrigin.value = true;
    const { row, host } = await render(true);
    expect(row()).toBeNull();
    expect(host.types()).toEqual([]);
  });
});
