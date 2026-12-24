// A HostClientCore on a transport and timers the test drives.
import { vi } from "vitest";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import type { CacheStorage } from "../clientSharedTypes.ts";
import type { HostAccessRefusal } from "../connectionLifecycle.ts";
import { memoryStorage } from "../outbox.ts";
import { CARDS_STATUS_WAIT_MS } from "./connection.ts";
import { HostClientCore } from "./core.ts";
import type { HostClientPlatform, HostClientTransport } from "./platform.ts";

type Pending = { readonly run: () => void; readonly ms: number; cleared: boolean };

export function setup(options: { readonly waitForStatus?: boolean; readonly hidden?: boolean; readonly raf?: boolean; readonly cache?: CacheStorage } = {}) {
  const sent: ClientFrame[] = [];
  let deliver: (frame: HostFrame) => void = () => {};
  let deliverRefusal: (reason: HostAccessRefusal) => void = () => {};
  let transition: Parameters<HostClientTransport["onState"]>[0] = () => {};
  const transport: HostClientTransport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame: (cb) => { deliver = cb; return () => {}; },
    onState: cb => { transition = cb; return () => {}; },
    onRefusal: (cb) => { deliverRefusal = cb; return () => {}; },
    close: () => {},
  };
  const timers: Pending[] = [];
  const rafQueue: Array<{ id: number; run: () => void; cancelled: boolean }> = [];
  let nextRaf = 1;
  const platform = {
    timers: {
      setTimeout: (run: () => void, ms: number) => { const timer: Pending = { run, ms, cleared: false }; timers.push(timer); return timer; },
      clearTimeout: (handle: unknown) => { (handle as Pending).cleared = true; },
    },
    queueMicrotask: vi.fn<(run: () => void) => void>(),
    hasAnimationFrames: () => options.raf ?? false,
    requestAnimationFrame: vi.fn<(run: () => void) => number>((run) => {
      const id = nextRaf++;
      rafQueue.push({ id, run, cancelled: false });
      return id;
    }),
    cancelAnimationFrame: vi.fn<(handle: number) => void>((handle) => {
      const entry = rafQueue.find((r) => r.id === handle);
      if (entry) entry.cancelled = true;
    }),
    documentHidden: () => options.hidden ?? false,
    perfHook: () => undefined,
    monotonicNow: () => 0,
    recordSendTrace: vi.fn<HostClientPlatform["recordSendTrace"]>(),
    sendTraceDigest: (id: string) => `digest:${id}`,
    recordCardsReset: vi.fn<HostClientPlatform["recordCardsReset"]>(),
    hostHttpBase: () => "http://host.test",
    sanitizeProviders: () => [],
    remoteThreadContextError: () => null,
    remoteProviderFlowsOutdatedError: vi.fn<HostClientPlatform["remoteProviderFlowsOutdatedError"]>(),
    botSessionThreadId: vi.fn<HostClientPlatform["botSessionThreadId"]>(() => "bot-thread"),
    computerUseStopped: vi.fn<HostClientPlatform["computerUseStopped"]>(),
    warn: vi.fn(),
    error: vi.fn(),
  } satisfies HostClientPlatform;
  const client = new HostClientCore(transport, { outbox: memoryStorage(), cache: options.cache ?? null, demo: null, platform, ...(options.waitForStatus ? { cardsWaitForStatus: true } : {}) });
  const endCardsWait = () => { for (const timer of timers) if (timer.ms === CARDS_STATUS_WAIT_MS && !timer.cleared) timer.run(); };
  const flushRaf = () => {
    const pending = rafQueue.splice(0, rafQueue.length);
    for (const item of pending) if (!item.cancelled) item.run();
  };
  return {
    client,
    platform,
    sent,
    timers,
    flushRaf,
    endCardsWait,
    transition,
    deliver: (frame: unknown) => deliver(frame as HostFrame),
    deliverRefusal: (reason: HostAccessRefusal) => deliverRefusal(reason),
  };
}

export const card = (id: string): ThreadCard => ({ id, kind: "thread", title: id, status: "idle", cardSeq: 1, updatedAt: "2026-12-09T00:00:00Z" }) as unknown as ThreadCard;
