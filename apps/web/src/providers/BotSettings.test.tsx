// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "./deferredModelPicker.ts";
import { BotChat } from "../app/BotChat.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import { BotChatTestTransport, botRow, installTimelineDomShims, makeBotCard } from "../bot-home/botChatTestHarness.tsx";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { BotModelCard } from "./BotSettings.tsx";
import { ProvidersProvider, useProviderHandoff } from "./context.tsx";
import { __resetFavoritesCacheForTests, favoriteKey } from "./favorites.ts";
import { hostProviderPort, type HostProviderPort } from "./hostProviderPort.ts";
import { useProviderLock } from "./lock.ts";
import { modelChangePending, useBotModelChange, type Selection } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
let restoreTimeline: () => void;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function allSevenProviders(): ServerProviderEntry[] {
  const base = demoProviderEntries("2026-12-01T10:00:00.000Z");
  return base.map((entry): ServerProviderEntry => {
    if (entry.instanceId === "grok") return { ...entry, enabled: true };
    if (entry.instanceId !== "claudeAgent" && entry.instanceId !== "antigravity") return entry;

    const { message: _msg, ...probe } = entry.probe;
    const claude = entry.instanceId === "claudeAgent";
    return {
      ...entry,
      enabled: true,
      probe: {
        ...probe,
        status: "ready",
        auth: { status: "authenticated", label: claude ? "Claude Pro" : "Google" },
        models: claude ? probe.models : [
          { slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro", isCustom: false, isDefault: true, capabilities: null },
        ],
      },
    };
  });
}

function makePort(entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined),
  } as unknown as HostProviderPort;
}

class TestTransport extends BotChatTestTransport {
  override send(frame: ClientFrame) {
    super.send(frame);
    if (frame.type === "client_settings_get" && frame.reqId) {
      queueMicrotask(() => this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} }));
    }
  }
}

function startedCard(id: string, overrides: Partial<ThreadCard>, cwd = "/repo"): ThreadCard {
  return makeBotCard(id, {
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd,
    },
    engineRef: { driver: "codex", id: "native-codex-1" },
    updatedAt: "2026-12-01T10:00:00Z",
    appliedSeq: 5,
    cardSeq: 5,
    ...overrides,
  });
}

function openPicker(host: HTMLElement) {
  const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!;
  act(() => trigger.click());
}

const modelRow = (name: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) => b.textContent?.includes(name));

beforeEach(() => {
  document.body.innerHTML = "";
  window.localStorage.clear();
  HTMLElement.prototype.scrollIntoView = vi.fn();
  restoreTimeline = installTimelineDomShims();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  restoreTimeline();
  vi.restoreAllMocks();
});

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("BotModelCard multi-provider selection", () => {
  it("allows picking across Codex, Claude, Antigravity, Grok, OpenCode, and Pi without any provider lock", () => {
    const entries = allSevenProviders();
    const onChange = vi.fn();

    const host = render(
      <ProvidersProvider port={makePort(entries)}>
        <BotModelCard
          name="GOAT"
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          onChange={onChange}
          error={null}
        />
      </ProvidersProvider>,
    );

    expect(host.textContent).toContain(
      "New messages to this bot use this provider and model. Running work keeps its model, and conversation history stays intact.",
    );

    openPicker(host);

    // Zero locked-out providers on the rail.
    expect(document.querySelector("[data-locked-out]")).toBeNull();

    const targets: Array<{ railLabel: string; modelText: string; expected: Selection }> = [
      { railLabel: "Claude", modelText: "Claude Opus 5.5", expected: { instanceId: "claudeAgent", model: "claude-opus-5-5" } },
      { railLabel: "Antigravity", modelText: "Gemini 3.5 Pro", expected: { instanceId: "antigravity", model: "gemini-3.5-pro" } },
      { railLabel: "Grok", modelText: "Grok Code", expected: { instanceId: "grok", model: "grok-code" } },
      { railLabel: "OpenCode", modelText: "GPT-5 (OpenAI)", expected: { instanceId: "opencode", model: "openai/gpt-5" } },
      { railLabel: "Pi", modelText: "Pi settings model", expected: { instanceId: "pi", model: "default" } },
      { railLabel: "Codex", modelText: "GPT-6.1 Terra", expected: { instanceId: "codex", model: "gpt-6.1-terra" } },
    ];

    for (const target of targets) {
      const rail = document.querySelector<HTMLButtonElement>(`button[aria-label="${target.railLabel}"]`);
      expect(rail, `rail ${target.railLabel}`).not.toBeNull();
      act(() => {
        rail!.click();
      });
      const row = modelRow(target.modelText);
      expect(row, `model ${target.modelText}`).not.toBeNull();
      expect(row!.disabled).toBe(false);
      act(() => {
        row!.click();
      });
      expect(onChange).toHaveBeenLastCalledWith(target.expected);
    }
  });
});

describe("useBotModelChange", () => {
  it("sends update_bot in order, marks applying/modelChangePending while in flight, and surfaces refusal errors", async () => {
    const resolvers: Array<(value: { ok: boolean; error?: { message: string } }) => void> = [];
    const calls: unknown[] = [];
    const client = {
      command: vi.fn((cmd: unknown) => {
        calls.push(cmd);
        return new Promise<{ ok: boolean; error?: { message: string } }>((resolve) => {
          resolvers.push(resolve);
        });
      }),
      getSnapshot: () => ({ state: { cards: {}, bots: {} }, connection: "open" }),
      subscribe: () => () => {},
      setDocumentHidden: vi.fn(),
    } as unknown as HostClient;

    let latestState: ReturnType<typeof useBotModelChange> | null = null;
    function Probe({ current }: { current: Selection }) {
      latestState = useBotModelChange("main", "t-main", current);
      return null;
    }

    const initial: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };
    render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <Probe current={initial} />
      </HostProvider>,
    );

    // Queue two changes back-to-back: Claude then Antigravity.
    act(() => {
      latestState!.change?.({ instanceId: "claudeAgent", model: "claude-opus-5-5" });
      latestState!.change?.({ instanceId: "antigravity", model: "gemini-3.5-pro" });
    });

    // Immediately shows the latest pick and marks applying + modelChangePending on threadId.
    expect(latestState!.selection).toEqual({ instanceId: "antigravity", model: "gemini-3.5-pro" });
    expect(latestState!.applying).toBe(true);
    expect(modelChangePending("t-main")).toBe(true);

    // Flush microtask so the first queued update_bot goes out; the second waits behind it.
    await act(async () => {
      await Promise.resolve();
    });
    expect(calls).toEqual([
      {
        type: "update_bot",
        botId: "main",
        defaultModelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
      },
    ]);

    // Complete first command; second command now dispatches in order.
    await act(async () => {
      resolvers[0]!({ ok: true });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(calls).toHaveLength(2);
    expect(calls[1]).toEqual({
      type: "update_bot",
      botId: "main",
      defaultModelSelection: { instanceId: "antigravity", model: "gemini-3.5-pro" },
    });

    // Refuse second command: error surfaces and selection reverts to current.
    await act(async () => {
      resolvers[1]!({ ok: false, error: { message: "Provider is disabled." } });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(latestState!.applying).toBe(false);
    expect(modelChangePending("t-main")).toBe(false);
    expect(latestState!.error).toBe("Provider is disabled.");
    expect(latestState!.selection).toEqual(initial);
  });

  async function openBotChat(threadId: string, status: "idle" | "running", line: string) {
    const entries = allSevenProviders();
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = startedCard(threadId, { status, latestAnswerExcerpt: line });
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards")!;
    if (cardsSub.type === "subscribe_cards") {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 5 } });
    }

    const bot: BotRowData = {
      ...botRow(card),
      purpose: "Chief of staff",
      state: status === "idle" ? "idle" : "working",
      line,
    };

    const host = render(
      <HostProvider value={{ client, now: () => new Date("2026-12-01T10:01:00Z"), desktop: false, build: null }}>
        <ProvidersProvider port={makePort(entries)}>
          <BotChat bot={bot} onOpenTask={vi.fn()} />
        </ProvidersProvider>
      </HostProvider>,
    );

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    openPicker(host);
    return { host, transport };
  }

  async function pickOpus(tab: "Claude" | "Favorites") {
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="' + tab + '"]')?.click();
    });
    const opusRow = modelRow("Claude Opus 5.5");
    expect(opusRow).not.toBeNull();
    await act(async () => {
      opusRow!.click();
      await Promise.resolve();
    });
  }

  it("BotChat composer BotModelPicker is unlocked on a started bot thread and emits update_bot", async () => {
    const { transport } = await openBotChat("t-bot-1", "idle", "Done.");
    // Even with a live engineRef on Codex, the bot picker is NOT locked.
    expect(document.querySelector("[data-locked-out]")).toBeNull();

    await pickOpus("Claude");

    const updateFrame = transport.sent.find((f) => f.type === "update_bot");
    expect(updateFrame).toMatchObject({
      type: "update_bot",
      botId: "main",
      defaultModelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
    });
    expect(transport.sent.some((f) => f.type === "change_thread")).toBe(false);
  });

  it("defers cross-provider Favorites picks during an active bot turn and only interrupts via Switch now", async () => {
    localStorage.setItem(
      "goat2.favoriteModels",
      JSON.stringify([favoriteKey("claudeAgent", "claude-opus-5-5")]),
    );
    __resetFavoritesCacheForTests();

    const { host, transport } = await openBotChat("t-bot-run", "running", "");
    await pickOpus("Favorites");

    // Deferred: neither stop_thread nor update_bot has been sent yet.
    expect(transport.sent.some((f) => f.type === "stop_thread")).toBe(false);
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    expect(host.querySelector("[data-deferred-switch-notice]")?.textContent).toBe("Switching to Opus 5.5 next turn");

    // Clicking Switch now stops the running bot thread and then dispatches update_bot.
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-deferred-switch-now]")?.click();
      await Promise.resolve();
    });
    const stopFrame = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "stop_thread" }> => f.type === "stop_thread" && f.threadId === "t-bot-run",
    );
    expect(stopFrame).toBeDefined();

    await act(async () => {
      transport.emit({ type: "command_result", reqId: stopFrame!.reqId, ok: true, value: { threadId: "t-bot-run" } });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(transport.sent.some((f) => f.type === "update_bot" && f.botId === "main")).toBe(true);
    localStorage.removeItem("goat2.favoriteModels");
    __resetFavoritesCacheForTests();
  });
});

describe("FakeHost update_bot cross-provider sync", () => {
  it("updates both bot profile and session thread card, clearing engineRef only when provider changes", async () => {
    const frames: HostFrame[] = [];
    const fake = new FakeHost(
      {
        epoch: "e1",
        bots: [
          {
            botId: "main",
            name: "GOAT",
            purpose: "Chief of staff",
            face: { shape: "squircle", color: "goat", goat: true },
            role: "main",
            sessionThreadId: "t-main",
            defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
          },
        ],
        threads: {
          "t-main": {
            card: startedCard("t-main", {
              engineRef: { driver: "codex", id: "native-1" },
              followUpMode: "followup",
              updatedAt: "2026-12-01T10:00:00.000Z",
              appliedSeq: 0,
              cardSeq: 1,
            }, "~"),
            lines: [],
          },
        },
      },
      { latency: 0, now: () => "2026-12-01T10:01:00.000Z" },
    );
    fake.onFrame((f) => frames.push(f));
    fake.reconnect();
    fake.send({ type: "subscribe_cards", subId: "sub-1", after: null });
    await Promise.resolve();
    frames.length = 0;

    // Same-provider update keeps engineRef intact.
    fake.send({
      type: "update_bot",
      reqId: "r-1",
      clientRequestId: "c-1",
      botId: "main",
      defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
    });
    await Promise.resolve();
    const sameCard = [...frames].reverse().find((f) => f.type === "card_changed");
    expect(sameCard?.type === "card_changed" ? sameCard.card.engine.modelSelection : null).toEqual({
      instanceId: "codex",
      model: "gpt-6.1-terra",
    });
    expect(sameCard?.type === "card_changed" ? sameCard.card.engineRef : null).toEqual({
      driver: "codex",
      id: "native-1",
    });

    frames.length = 0;

    // Cross-provider update updates providerInstanceId + modelSelection and clears engineRef.
    fake.send({
      type: "update_bot",
      reqId: "r-2",
      clientRequestId: "c-2",
      botId: "main",
      defaultModelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
    });
    await Promise.resolve();
    const crossCard = [...frames].reverse().find((f) => f.type === "card_changed");
    const crossBot = [...frames].reverse().find((f) => f.type === "bot_changed");
    expect(crossBot?.type === "bot_changed" ? crossBot.bot.defaultModelSelection : null).toEqual({
      instanceId: "claudeAgent",
      model: "claude-opus-5-5",
    });
    expect(crossCard?.type === "card_changed" ? crossCard.card.engine : null).toMatchObject({
      providerInstanceId: "claudeAgent",
      modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
    });
    expect(crossCard?.type === "card_changed" ? crossCard.card.engineRef : "missing").toBeNull();
  });
});

describe("providerHandoff wiring (HostClient -> ProvidersProvider -> useProviderLock)", () => {
  it("forwards HostFrame.providers.providerHandoff through ProviderFeedState, useProviderHandoff, and useProviderLock", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const port = hostProviderPort(client);
    const startedUserCard = startedCard("t-user-1", {
      kind: "user",
      title: "Work",
      botId: null,
      engineRef: { driver: "codex", id: "session-1" },
      latestAnswerExcerpt: "Ready.",
      appliedSeq: 2,
      cardSeq: 2,
    });
    const startedBotCard: ThreadCard = { ...startedUserCard, id: "t-bot-1", kind: "bot", botId: "goat" };

    let observedHandoff = false;
    let observedUserLock: ReturnType<typeof useProviderLock> = null;
    let observedBotLock: ReturnType<typeof useProviderLock> = null;
    function Probe() {
      observedHandoff = useProviderHandoff();
      observedUserLock = useProviderLock(startedUserCard);
      observedBotLock = useProviderLock(startedBotCard);
      return null;
    }

    render(
      <ProvidersProvider port={port}>
        <Probe />
      </ProvidersProvider>,
    );

    const sub = transport.sent.find((f) => f.type === "subscribe_providers");
    expect(sub?.type).toBe("subscribe_providers");
    const subId = sub?.type === "subscribe_providers" ? sub.subId : "";
    const entries = allSevenProviders();

    // Without providerHandoff: regular started user thread stays locked to Codex; bot thread is always unlocked.
    act(() => {
      transport.emit({ type: "providers", subId, providers: entries });
    });
    expect(observedHandoff).toBe(false);
    expect(observedUserLock).toEqual({ driver: "codex", acpAgentId: null });
    expect(observedBotLock).toBeNull();

    // When host sends providerHandoff: true, useProviderHandoff becomes true while regular thread lock stays G9-preserved.
    act(() => {
      transport.emit({ type: "providers", subId, providers: entries, providerHandoff: true });
    });
    expect(observedHandoff).toBe(true);
    expect(observedUserLock).toEqual({ driver: "codex", acpAgentId: null });
    expect(observedBotLock).toBeNull();

    port.dispose();
  });
});
