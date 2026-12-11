// @vitest-environment jsdom
// Settings › Storage › Disk usage › GOAT folders: the host's read-only measure_storage (host_status.storageMeasure).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StorageMeasurement } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { SETTINGS_STORAGE_PATH } from "../../../settings/SettingsMode.tsx";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { V1I18n } from "./i18n.tsx";
import { StorageSettingsScreen } from "./StorageSettingsScreen.tsx";
import { storageMeasurementRows } from "./storageMeasurement.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const hostedOrigin = vi.hoisted(() => ({ value: false }));
vi.mock("../../../hosted/hostedRuntime.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../hosted/hostedRuntime.ts")>()),
  isHostedBrowserOrigin: () => hostedOrigin.value,
}));

type Answer = { readonly ok: true; readonly measurement: StorageMeasurement } | { readonly ok: false; readonly code: string; readonly message: string };

/** The demo host, plus a host that serves storage measurement (host_status.storageMeasure) with scripted answers. */
class MeasuringHost implements Transport {
  private readonly inner: FakeHost;
  private readonly capable: boolean;
  readonly measured: ClientFrame[] = [];
  answers: Answer[] = [];
  private readonly frames = new Set<(frame: HostFrame) => void>();
  constructor(inner: FakeHost, capable: boolean) {
    this.inner = inner;
    this.capable = capable;
  }
  get state(): ConnectionState { return this.inner.state; }
  send(frame: ClientFrame): void {
    if (frame.type !== "measure_storage") { this.inner.send(frame); return; }
    this.measured.push(frame);
    const answer = this.answers.shift();
    if (!answer) return;
    const reply: HostFrame = answer.ok
      ? { type: "command_result", reqId: frame.reqId, ok: true, value: { storageMeasurement: answer.measurement } }
      : { type: "command_result", reqId: frame.reqId, ok: false, error: { code: answer.code, reason: answer.code, message: answer.message, retryable: true } } as HostFrame;
    queueMicrotask(() => { for (const cb of this.frames) cb(reply); });
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frames.add(cb);
    const stop = this.inner.onFrame((frame) => cb(frame.type === "host_status" && this.capable ? ({ ...frame, storageMeasure: true } as HostFrame) : frame));
    return () => { this.frames.delete(cb); stop(); };
  }
  onState(cb: (state: ConnectionState) => void): () => void { return this.inner.onState(cb); }
  close(): void { this.inner.close(); }
}

let cleanup: (() => void) | null = null;

async function flush(ticks = 6) {
  for (let i = 0; i < ticks; i += 1) await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function render(capable: boolean) {
  const host = new MeasuringHost(new FakeHost(demoWorld(), { now: () => "2026-12-11T12:00:00.000Z" }), capable);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(HostProvider, { value: { client, now: () => new Date("2026-12-11T12:00:00.000Z"), desktop: false, build: null } },
      createElement(V1I18n, null, createElement(StorageSettingsScreen, {}))));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); client.close(); };
  await flush();
  return { host, container, folders: () => container.querySelector("[data-storage-measurement]") };
}

function click(button: Element | null | undefined) {
  if (!(button instanceof HTMLButtonElement)) throw new Error("missing button");
  act(() => { button.click(); });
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

describe("storageMeasurementRows", () => {
  it("lists measured categories largest first and drops empty ones", () => {
    expect(storageMeasurementRows({ status: "complete", categories: { logs: 10, threads: 4096, temp: 0, voice_models: 900 }, threads: {}, totalBytes: 5006, recoverableBytes: null }))
      .toEqual([{ category: "threads", bytes: 4096 }, { category: "voice_models", bytes: 900 }, { category: "logs", bytes: 10 }]);
  });
});

describe("Settings › Storage › GOAT folders (measure_storage)", () => {
  it("measures the host's folders on request and lists them largest first", async () => {
    const { host, container, folders } = await render(true);
    const row = folders();
    expect(row?.textContent).toContain("GOAT folders");
    expect(host.measured).toHaveLength(0);
    host.answers.push({ ok: true, measurement: { status: "complete", categories: { threads: 3 * 1024 * 1024, logs: 2048 }, threads: {}, totalBytes: 3 * 1024 * 1024 + 2048, recoverableBytes: null } });
    click(row?.querySelector("button"));
    await flush();
    expect(host.measured.map((f) => f.type)).toEqual(["measure_storage"]);
    const items = [...container.querySelectorAll("[data-storage-measurement-category]")].map((el) => el.getAttribute("data-storage-measurement-category"));
    expect(items).toEqual(["threads", "logs"]);
    expect(folders()?.textContent).toContain("3.00 MB");
    expect(folders()?.textContent).toContain("Threads");
    expect(folders()?.textContent).not.toContain("not available on this host yet");
  });

  it("says when the scan stopped early and offers to measure again after an error", async () => {
    const { host, folders } = await render(true);
    host.answers.push({ ok: false, code: "timeout", message: "The host did not answer in time." });
    click(folders()?.querySelector("button"));
    await flush();
    expect(folders()?.querySelector("[role=alert]")?.textContent).toContain("The host did not answer in time.");
    host.answers.push({ ok: true, measurement: { status: "partial", categories: { logs: 10 }, threads: {}, totalBytes: 10, recoverableBytes: null } });
    click(folders()?.querySelector("button"));
    await flush();
    expect(folders()?.querySelector("[role=alert]")).toBeNull();
    expect(folders()?.getAttribute("data-storage-measurement-status")).toBe("partial");
  });

  it("keeps the unavailable state on a host without storage measurement", async () => {
    const { folders, container } = await render(false);
    expect(folders()).toBeNull();
    expect(container.querySelector("#storage-disk-usage")?.textContent).toContain("GOAT folders");
  });

  it("sends one scan for a double click", async () => {
    const { host, folders } = await render(true);
    host.answers.push({ ok: true, measurement: { status: "complete", categories: { logs: 10 }, threads: {}, totalBytes: 10, recoverableBytes: null } });
    const button = folders()?.querySelector("button");
    act(() => { button?.click(); button?.click(); });
    await flush();
    expect(host.measured).toHaveLength(1);
  });

  it("offers no measurement on the hosted web, whose Pen session the host refuses it on", async () => {
    hostedOrigin.value = true;
    const { folders, host } = await render(true);
    expect(folders()).toBeNull();
    expect(host.measured).toHaveLength(0);
  });
});
