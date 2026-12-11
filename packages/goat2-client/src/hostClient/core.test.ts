// HostClientCore in plain Node: it runs on the platform port alone (no DOM, timers or console of its own), and each
// effect the browser used to get from a global now goes through the platform member that names it.
import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { CARD_PUBLISH_HIDDEN_MS, CARD_PUBLISH_MS } from "../clientSharedTypes.ts";
import { memoryStorage } from "../outbox.ts";
import { HostClientCore } from "./core.ts";
import type { HostClientPlatform, HostClientTransport } from "./platform.ts";

type Pending = { readonly run: () => void; readonly ms: number; cleared: boolean };

function setup(options: { readonly hidden?: boolean } = {}) {
  const sent: ClientFrame[] = [];
  let deliver: (frame: HostFrame) => void = () => {};
  const transport: HostClientTransport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame: (cb) => { deliver = cb; return () => {}; },
    onState: () => () => {},
    close: () => {},
  };
  const timers: Pending[] = [];
  const platform = {
    timers: {
      setTimeout: (run: () => void, ms: number) => { const timer: Pending = { run, ms, cleared: false }; timers.push(timer); return timer; },
      clearTimeout: (handle: unknown) => { (handle as Pending).cleared = true; },
    },
    queueMicrotask: vi.fn<(run: () => void) => void>(),
    hasAnimationFrames: () => false,
    requestAnimationFrame: vi.fn<(run: () => void) => number>(() => 0),
    cancelAnimationFrame: vi.fn<(handle: number) => void>(),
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
  const client = new HostClientCore(transport, { outbox: memoryStorage(), cache: null, demo: null, platform });
  return { client, platform, sent, timers, deliver: (frame: unknown) => deliver(frame as HostFrame) };
}

const card = (id: string): ThreadCard => ({ id, kind: "thread", title: id, status: "idle", cardSeq: 1, updatedAt: "2026-12-09T00:00:00Z" }) as unknown as ThreadCard;

describe("sign_in_changed", () => {
  it("reaches every watcher with its kind, keeps going past a failing watcher, and stops after unsubscribe", () => {
    const { client, platform, deliver } = setup();
    const heard: string[] = [];
    const stop = client.watchSignInChanged((kind) => heard.push(`a:${kind}`));
    client.watchSignInChanged(() => { throw new Error("boom"); });
    client.watchSignInChanged((kind) => heard.push(`b:${kind}`));
    deliver({ type: "sign_in_changed", kind: "mcpOAuth" });
    stop();
    deliver({ type: "sign_in_changed", kind: "githubApp" });
    expect(heard).toEqual(["a:mcpOAuth", "b:mcpOAuth", "b:githubApp"]);
    expect(platform.warn).toHaveBeenCalledTimes(2);
  });
});

describe("HostClientCore on its platform", () => {
  it("subscribes on an open transport and answers a command by its reqId, timing it on the platform's timers", async () => {
    const { client, sent, timers, deliver } = setup();
    expect(sent[0]).toMatchObject({ type: "subscribe_cards", subId: "cards-1", includeRemote: true });

    const answered = client.measureStorage("cr-1");
    const frame = sent.at(-1) as { type: string; reqId: string; clientRequestId: string };
    expect(frame).toMatchObject({ type: "measure_storage", clientRequestId: "cr-1" });
    const bound = timers.at(-1);
    expect(bound?.ms).toBe(client.commandTimeoutMs);
    deliver({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
    await expect(answered).resolves.toMatchObject({ ok: true, reqId: frame.reqId });
    expect(bound?.cleared).toBe(true);

    const lost = client.measureStorage("cr-2");
    timers.at(-1)?.run();
    await expect(lost).resolves.toMatchObject({ ok: false });
  });

  it.each([
    { hidden: false, ms: CARD_PUBLISH_MS },
    { hidden: true, ms: CARD_PUBLISH_HIDDEN_MS },
  ])("publishes cards on the platform timer at the cadence for a hidden=$hidden window", ({ hidden, ms }) => {
    const { client, timers, deliver } = setup({ hidden });
    const heard = vi.fn();
    client.subscribe(heard);
    deliver({ type: "card_changed", subId: "cards-1", card: card("t1") });
    const publish = timers.find((timer) => timer.ms === ms);
    expect(publish).toBeDefined();
    expect(heard).not.toHaveBeenCalled();
    publish?.run();
    expect(heard).toHaveBeenCalled();
    expect(Object.keys(client.getSnapshot().state.cards)).toEqual(["t1"]);
  });

  it("tells the platform once when computer use is stopped", () => {
    const { platform, deliver } = setup();
    deliver({ type: "computer_use_state", emergencyStopped: true, reason: "hotkey", stoppedAt: 1 });
    deliver({ type: "computer_use_state", emergencyStopped: true, reason: "hotkey", stoppedAt: 1 });
    expect(platform.computerUseStopped).toHaveBeenCalledTimes(1);
    expect(platform.computerUseStopped).toHaveBeenCalledWith("hotkey");
  });

  it("reads a bot without a profile from the platform's bot rows and traces the outbox through the platform", () => {
    const { client, platform } = setup();
    expect(client.resolveTarget({ botId: "b1" })).toBe("bot-thread");
    expect(platform.botSessionThreadId).toHaveBeenCalledWith(client.getSnapshot().state, "b1");

    const entry = client.sendMessage({ threadId: "t1" }, "hello", "followup");
    const stages = platform.recordSendTrace.mock.calls.map(([event]) => event.stage);
    expect(stages).toEqual(expect.arrayContaining(["outbox_before_persist", "flush_gate"]));
    expect(platform.recordSendTrace).toHaveBeenCalledWith(expect.objectContaining({ clientRequestId: entry.clientRequestId, stage: "flush_gate" }));
  });

  it("warns through the platform when a providers watcher throws, and the other watchers still hear the list", () => {
    const { client, platform, sent, deliver } = setup();
    const heard = vi.fn();
    client.watchProviders(() => { throw new Error("boom"); });
    client.watchProviders(heard);
    const subscribe = sent.find((frame) => frame.type === "subscribe_providers") as { subId: string };
    deliver({ type: "providers", subId: subscribe.subId, providers: [] });
    expect(platform.warn).toHaveBeenCalledWith("[goat2] providers watcher failed", expect.any(Error));
    expect(heard).toHaveBeenCalledWith([]);
  });

  it("hands notification_dismissed frames to its watchers until they unsubscribe (N-2)", () => {
    const { client, deliver } = setup();
    const seen: unknown[] = [];
    const stop = client.watchNotificationDismissed((frame) => seen.push(frame));
    const frame = { type: "notification_dismissed", sequence: 3, threadId: "t1", reason: "thread_read", threadOpenAsks: 0 };
    deliver(frame);
    expect(seen).toEqual([frame]);
    stop();
    deliver({ ...frame, sequence: 4 });
    expect(seen).toHaveLength(1);
  });
});
