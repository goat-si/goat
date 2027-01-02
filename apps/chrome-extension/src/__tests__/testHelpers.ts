// Deterministic fake clock and in-memory storage helpers for unit tests.

import { vi } from "vitest";
import type { KeyValueStorage } from "../auth.ts";
import { DebuggerManager, type DebuggerChromeApi } from "../debugger.ts";
import type { DebuggerManagerCallbacks } from "../debuggerPolicy.ts";
import { DownloadGuardManager, type DownloadChangedListener, type FilenameListener } from "../downloads.ts";
import { HumanYieldManager } from "../humanYield.ts";
import type { ClockAdapter } from "../nativePort.ts";
import type { CdpEventFrame, DownloadEventFrame, HumanResumeFrame } from "../protocol.ts";
import type { PanelFallbackChromeApi } from "../uiPanelFallback.ts";
import { UrlGuard } from "../urlGuard.ts";
import type { VaultPermissionGate } from "../vaultPermissionGate.ts";

interface ScheduledTask {
  readonly id: number;
  readonly fn: () => void;
  dueMonoMs: number;
  readonly intervalMs: number | null;
  cancelled: boolean;
}

export function deferred(): { readonly promise: Promise<void>; readonly resolve: () => void } {
  let resolve = (): void => {};
  return { promise: new Promise<void>((done) => { resolve = done; }), resolve: () => resolve() };
}

export class FakeClock implements ClockAdapter {
  private wallMs: number;
  private monoMs: number;
  private nextId = 1;
  private readonly tasks = new Map<number, ScheduledTask>();

  constructor(initialWallMs: number = 1_796_970_000_000, initialMonoMs: number = 0) {
    this.wallMs = initialWallMs;
    this.monoMs = initialMonoMs;
  }

  wallNow(): number {
    return this.wallMs;
  }

  monoNow(): number {
    return this.monoMs;
  }

  // discipline-allow: test-fixed-sleep FakeClock implements ClockAdapter.setTimeout virtually in memory with zero real sleeping
  setTimeout(fn: () => void, ms: number): ReturnType<typeof setTimeout> {
    const id = this.nextId++;
    this.tasks.set(id, {
      id,
      fn,
      dueMonoMs: this.monoMs + Math.max(0, ms),
      intervalMs: null,
      cancelled: false,
    });
    return id as unknown as ReturnType<typeof setTimeout>;
  }

  clearTimeout(id: ReturnType<typeof setTimeout>): void {
    const numId = id as unknown as number;
    const task = this.tasks.get(numId);
    if (task) {
      task.cancelled = true;
      this.tasks.delete(numId);
    }
  }

  setInterval(fn: () => void, ms: number): ReturnType<typeof setInterval> {
    const id = this.nextId++;
    const step = Math.max(1, ms);
    this.tasks.set(id, {
      id,
      fn,
      dueMonoMs: this.monoMs + step,
      intervalMs: step,
      cancelled: false,
    });
    return id as unknown as ReturnType<typeof setInterval>;
  }

  clearInterval(id: ReturnType<typeof setInterval>): void {
    this.clearTimeout(id as unknown as ReturnType<typeof setTimeout>);
  }

  jumpWall(deltaMs: number): void {
    this.wallMs += deltaMs;
  }

  /** Runs what is due first by then, if anything is. */
  private runNext(targetMono: number): boolean {
    let earliest: ScheduledTask | undefined;
    for (const task of this.tasks.values()) {
      if (task.cancelled || task.dueMonoMs > targetMono) continue;
      if (!earliest || task.dueMonoMs < earliest.dueMonoMs) earliest = task;
    }
    if (!earliest) return false;
    this.moveTo(earliest.dueMonoMs);
    if (earliest.intervalMs !== null) earliest.dueMonoMs += earliest.intervalMs;
    else this.tasks.delete(earliest.id);
    earliest.fn();
    return true;
  }

  private moveTo(monoMs: number): void {
    this.wallMs += monoMs - this.monoMs;
    this.monoMs = monoMs;
  }

  advance(deltaMs: number): void {
    const targetMono = this.monoMs + deltaMs;
    while (this.runNext(targetMono));
    this.moveTo(targetMono);
  }

  async advanceAsync(deltaMs: number, microtaskFlushes: number = 10): Promise<void> {
    const targetMono = this.monoMs + deltaMs;
    const flush = async (): Promise<void> => { for (let i = 0; i < microtaskFlushes; i++) await Promise.resolve(); };
    do await flush();
    while (this.runNext(targetMono));
    this.moveTo(targetMono);
    await flush();
  }
}

export class MemoryStorage implements KeyValueStorage {
  private readonly data = new Map<string, unknown>();

  async get(keys: string[]): Promise<Record<string, unknown>> {
    const out: Record<string, unknown> = {};
    for (const k of keys) {
      if (this.data.has(k)) {
        out[k] = this.data.get(k);
      }
    }
    return out;
  }

  async set(items: Record<string, unknown>): Promise<void> {
    for (const [k, v] of Object.entries(items)) {
      this.data.set(k, v);
    }
  }

  snapshot(): Record<string, unknown> {
    return Object.fromEntries(this.data.entries());
  }
}

export const OWN_EXT_ID = "abcdefghijklmnopabcdefghijklmnop";

export function makeTab(id: number, url: string, pendingUrl?: string): chrome.tabs.Tab {
  return {
    id,
    windowId: 1,
    url,
    ...(pendingUrl !== undefined ? { pendingUrl } : {}),
    title: `Tab ${id}`,
    active: true,
    pinned: false,
    incognito: false,
    discarded: false,
  };
}

export function makeDebuggerHarness(options: {
  readonly tabs?: Map<number, chrome.tabs.Tab>;
  readonly targets?: ChromeDebuggerTargetInfo[];
  readonly drivenTabs?: Set<number>;
  readonly vaultGate?: VaultPermissionGate;
  readonly attachImpl?: () => Promise<void>;
  readonly mitigateImpl?: (tabId: number) => Promise<number>;
  readonly restoreImpl?: (tabId: number) => Promise<void>;
  readonly onCdpNetworkInspect?: DebuggerManagerCallbacks["onCdpNetworkInspect"];
  readonly windowType?: "popup";
  /** Runs the scripts of the control bar and the watchers through sendCommandImpl. */
  readonly isWatched?: boolean;
  readonly selfOriginProbeResult?: unknown;
  readonly selfOriginProbeError?: boolean;
  readonly selfOriginProbePassThrough?: boolean;
  readonly sendCommandImpl?: (target: ChromeDebuggee, method: string, params?: Record<string, unknown>) => Promise<Record<string, unknown>>;
} = {}) {
  const clock = new FakeClock();
  const urlGuard = new UrlGuard();
  const tabs = options.tabs ?? new Map<number, chrome.tabs.Tab>([[10, makeTab(10, "https://app.example.com/")]]);
  const sent: Array<{ target: ChromeDebuggee; method: string; params?: Record<string, unknown> }> = [];
  const events: string[] = [];
  const frames: CdpEventFrame[] = [];
  const resumes: HumanResumeFrame[] = [];
  const whenAttachedChanged: Array<[canceled: number[], isReattaching: boolean]> = [];
  const attachSpy = vi.fn(async () => {
    if (options.attachImpl) await options.attachImpl();
  });
  const detachSpy = vi.fn(async (_target: ChromeDebuggee) => {});
  const mitigateSpy = options.mitigateImpl ? vi.fn(options.mitigateImpl) : undefined;
  const restoreSpy = options.restoreImpl ? vi.fn(options.restoreImpl) : undefined;

  const api: DebuggerChromeApi = {
    attach: attachSpy,
    detach: detachSpy,
    sendCommand: vi.fn(async (target, method, params) => {
      sent.push({ target, method, ...(params !== undefined ? { params } : {}) });
      if (method === "Runtime.evaluate" && typeof params?.["expression"] === "string" && params["expression"].includes("__goat2SelfOriginDomProbe") && !options.selfOriginProbePassThrough) {
        if (options.selfOriginProbeError === true) throw new Error("self-origin probe unavailable");
        return { result: { value: options.selfOriginProbeResult ?? { isGoatControlUi: false, marker: null, frameUrls: [], locationHref: null } } };
      }
      if (options.sendCommandImpl) return options.sendCommandImpl(target, method, params);
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
      if (method === "Runtime.evaluate") return { result: { value: { pageKind: null, targetKind: null, hasSecretInputs: false } } };
      return {};
    }),
    getTargets: async () => options.targets ?? [],
    getTab: async (id) => tabs.get(id) ?? null,
    getWindow: async () => ({ id: 1, focused: true, incognito: false, state: "normal", ...(options.windowType ? { type: options.windowType } : {}) }),
    isAllowedFileSchemeAccess: async () => false,
    getExtensionId: () => OWN_EXT_ID,
    ...(options.drivenTabs ? { isDrivenTab: (id: number) => options.drivenTabs?.has(id) === true } : {}),
    ...(mitigateSpy ? { mitigateForeignExtensionIframes: mitigateSpy } : {}),
    ...(restoreSpy ? { restoreForeignExtensionIframes: restoreSpy } : {}),
  };

  let dbg: DebuggerManager;
  const humanYield = new HumanYieldManager(
    {
      emitYield: () => {},
      emitResume: () => {},
      detachTabOnYield: async (id) => {
        await dbg.detachTab(id);
      },
      ...(options.isWatched ? { sendIsolatedEval: (...args: Parameters<DebuggerManager["evaluateInIsolatedWorld"]>) => dbg.evaluateInIsolatedWorld(...args) } : {}),
    },
    clock,
  );
  dbg = new DebuggerManager(
    humanYield.releasingInputOnDetach(api),
    urlGuard,
    humanYield,
    {
      emitCdpEvent: (frame) => { events.push(frame.method); frames.push(frame); },
      emitCdpDetach: () => {},
      emitHumanYield: () => {},
      emitHumanResume: (frame) => resumes.push(frame),
      emitTabRemoved: () => {},
      onAttachedTabsChanged: () => whenAttachedChanged.push([dbg.getUserCanceledTabIds(), dbg.isReattaching()]),
      ...(options.onCdpNetworkInspect ? { onCdpNetworkInspect: options.onCdpNetworkInspect } : {}),
    },
    clock,
    options.vaultGate,
  );

  return { dbg, clock, tabs, sent, events, frames, resumes, whenAttachedChanged, attachSpy, detachSpy, mitigateSpy, restoreSpy, humanYield, urlGuard };
}

/** A download guard with the listeners Chrome would call. download() reports one from its start to the question where it goes. */
export function makeDownloadGuard(hasPermission = true) {
  const clock = new FakeClock();
  const events: DownloadEventFrame[] = [];
  const filenameListeners = new Set<FilenameListener>();
  const changedListeners = new Set<DownloadChangedListener>();
  const createdListeners = new Set<(item: chrome.downloads.DownloadItem) => void>();
  const spies = {
    cancelSpy: vi.fn(async (_id: number) => {}),
    notifySpy: vi.fn((_title: string, _message: string) => {}),
    addFilenameSpy: vi.fn((fn: FilenameListener) => void filenameListeners.add(fn)),
    removeFilenameSpy: vi.fn((fn: FilenameListener) => void filenameListeners.delete(fn)),
  };
  const mgr = new DownloadGuardManager({
    hasDownloadsPermission: async () => hasPermission,
    hasNotificationsPermission: async () => true,
    cancelDownload: spies.cancelSpy,
    addDeterminingFilenameListener: spies.addFilenameSpy,
    removeDeterminingFilenameListener: spies.removeFilenameSpy,
    addChangedListener: (fn) => changedListeners.add(fn),
    removeChangedListener: (fn) => changedListeners.delete(fn),
    addCreatedListener: (fn) => createdListeners.add(fn),
    removeCreatedListener: (fn) => createdListeners.delete(fn),
    notifyBlocked: spies.notifySpy,
  }, (event) => events.push(event), clock);
  const suggested: Array<chrome.downloads.FilenameSuggestion | undefined> = [];
  const begun = (id: number, url: string, filename: string) => createdListeners.forEach((heard) => heard({ id, url, filename }));
  const download = (id: number, url: string, filename: string, mime?: string, atFirst = filename) => {
    begun(id, url, atFirst);
    filenameListeners.forEach((ask) => ask({ id, url, filename, ...(mime ? { mime } : {}) }, (suggestion) => suggested.push(suggestion)));
  };
  return { mgr, clock, events, filenameListeners, changedListeners, suggested, begun, download, ...spies };
}

/** The browser's windows, 1 an ordinary one and 2 an app's, and what the extension does with them. */
export function makePanelApi() {
  const windows = new Map<number, chrome.windows.Window>();
  const add = (id: number, type: "normal" | "app" | "popup", focused = true): chrome.windows.Window => {
    const win = { id, focused, incognito: false, state: "normal", type } as const;
    windows.set(id, win);
    return win;
  };
  add(1, "normal");
  add(2, "app");
  let nextId = 100;
  const createWindow = vi.fn(async (props: chrome.windows.CreateData) => add(nextId++, "popup", props.focused === true));
  const updateWindow = vi.fn(async (id: number) => windows.get(id) ?? Promise.reject(new Error("No window")));
  const openSidePanel = vi.fn(async (_options: { readonly windowId: number }) => {});
  const api: PanelFallbackChromeApi = { getWindow: async (id) => windows.get(id) ?? null, createWindow, updateWindow, openSidePanel, getPopupUrl: () => "chrome-extension://" + OWN_EXT_ID + "/popup.html" };
  return { windows, api, createWindow, updateWindow, openSidePanel };
}
