// @vitest-environment jsdom
// S5c-C2 (PRD v3 §2.4 B1-B3): the inline model/offline dock above a bot's composer and the caption under its replies,
// against the S5c-C1b wire (run.finished.modelUnavailable + resend hold, host_status.botModelPolicy,
// run.accepted.actualExecution, fleet machine state). Red-first: written before BotChat mounted the dock.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly className?: string;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    const { createElement: h, Fragment, useLayoutEffect } = require("react");
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: () => {},
        scrollToIndex: () => {},
        scrollToOffset: () => {},
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h(
      "div",
      { className: props.className, "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { BotChat } from "../app/BotChat.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId, type BotChatTestTransport } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let restore: (() => void) | null = null;
let unmount: (() => void) | null = null;
beforeEach(() => {
  window.localStorage.clear();
  restore = installTimelineDomShims();
});
afterEach(() => {
  unmount?.();
  unmount = null;
  restore?.();
  restore = null;
});

const AT = (s: number) => new Date(Date.UTC(2026, 10, 30, 9, 0, s)).toISOString();

async function hostStatus(transport: BotChatTestTransport, extra: Record<string, unknown>) {
  act(() => {
    for (const sub of transport.sent.filter((f) => f.type === "subscribe_host_status")) {
      if (sub.type !== "subscribe_host_status") continue;
      transport.emit({ type: "host_status", subId: sub.subId, pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 }, ...extra } as unknown as HostFrame);
    }
  });
  await flush();
}

/** Answers every open_machine sent so far as the host does once the link is up. */
function answerOpens(transport: BotChatTestTransport) {
  act(() => {
    for (const f of transport.sent) {
      if (f.type === "open_machine") transport.emit({ type: "command_result", reqId: f.reqId, ok: true, value: {} } as unknown as HostFrame);
    }
  });
}

async function emitLines(transport: BotChatTestTransport, threadId: string, events: ReadonlyArray<Record<string, unknown>>) {
  const subId = threadSubId(transport);
  act(() => {
    events.forEach((ev, i) => {
      transport.emit({ type: "thread_event", subId, threadId, line: makeLine(i + 1, AT(i + 1), ev as never) } as HostFrame);
    });
    transport.emit({ type: "thread_caught_up", subId, threadId, cursor: { epoch: "e1", seq: events.length } } as HostFrame);
  });
  await flush();
}

/** A bot turn the policy refused before sending: the input, its run, the resend hold and run.finished.modelUnavailable. */
function refusedRun(unavailable: Record<string, unknown>, text = "Summarize the PR") {
  return [
    { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-original" },
    { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null },
    { type: "request.opened", requestId: "rq-1", runId: "r-1", itemId: null, kind: "resend", summary: "The model could not run here, so nothing was sent. Retry or drop?", context: null, options: null, recommended: null, item: null, origin: null, expiresAt: null, secret: null, handoff: null },
    { type: "run.finished", runId: "r-1", outcome: "failed", reason: "model refused", modelUnavailable: unavailable },
  ];
}

const dock = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-bot-model-dock]");
const primary = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-model-dock-primary] button");
const secondary = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-model-dock-secondary] button");
const mutations = (sent: ReadonlyArray<ClientFrame>) => sent.filter((f) => f.type === "update_bot" || f.type === "change_thread" || f.type === "create_bot");

async function flush() {
  await act(async () => {
    for (let i = 0; i < 4; i++) {
      await Promise.resolve();
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
  });
}

function mountBot(card: ThreadCard, props: Partial<Parameters<typeof BotChat>[0]> = {}) {
  const { transport, client } = connectedClient(card);
  const row = { ...botRow(card), ...(card.botId && card.botId !== "main" ? { botId: card.botId, role: "member" as const, name: "Scout" } : {}) };
  const view = mountWithHost(client, <BotChat bot={row} onOpenTask={() => {}} {...props} />);
  unmount = () => { view.unmount(); client.close(); };
  return { transport, client, host: view.host };
}

function paste(textbox: HTMLElement, value: string) {
  const ev = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(ev, "clipboardData", { value: { getData: (t: string) => (t === "text/plain" ? value : ""), files: [], items: [], types: ["text/plain"] } });
  act(() => {
    textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    textbox.dispatchEvent(ev);
  });
}

const SELECTION = { instanceId: "codex", model: "gpt-5" };

describe("BotChat model dock (S5c-C2)", () => {
  it("Korean: the owner's copy for checking and the one-reply action", async () => {
    setWebLocaleForTest("ko");
    try {
      const { transport, host } = mountBot(makeBotCard("t-bot-1"));
      await hostStatus(transport, { botModelPolicy: true });
      await emitLines(transport, "t-bot-1", refusedRun({ reason: "unknown", selection: SELECTION }));
      expect(dock(host)?.querySelector("[data-model-dock-title]")?.textContent).toBe("연결과 모델 확인 중");
      expect(primary(host)?.textContent).toBe("다시 확인");
    } finally {
      setWebLocaleForTest(null);
    }
  });

  // Wave 6 PR-045: every web language gets the dock in its own words; it used to fall back to English for all but Korean.
  it.each([
    ["ja", "接続とモデルを確認中", "もう一度確認", "codex のサインインが必要です", "サインイン"],
    ["de", "Verbindung und Modell werden geprüft", "Erneut prüfen", "codex ist abgemeldet", "Anmelden"],
    ["zh", "正在检查连接和模型", "重新检查", "codex 已退出登录", "登录"],
  ] as const)("%s: the dock speaks the app's language", async (lang, checkingTitle, checkAgain, signedOutTitle, signIn) => {
    await loadWebLocale(lang);
    setWebLocaleForTest(lang);
    try {
      const { transport, host } = mountBot(makeBotCard("t-bot-1"));
      await hostStatus(transport, { botModelPolicy: true });
      await emitLines(transport, "t-bot-1", refusedRun({ reason: "unknown", selection: SELECTION }));
      expect(dock(host)?.querySelector("[data-model-dock-title]")?.textContent).toBe(checkingTitle);
      expect(primary(host)?.textContent).toBe(checkAgain);
      await emitLines(transport, "t-bot-1", refusedRun({ reason: "unauthenticated", selection: SELECTION }));
      expect(dock(host)?.querySelector("[data-model-dock-title]")?.textContent).toBe(signedOutTitle);
      expect(primary(host)?.textContent).toBe(signIn);
    } finally {
      setWebLocaleForTest(null);
    }
  });

  it.each([
    ["unauthenticated", "alert", "codex is signed out", "Sign in", null],
    ["not_installed", "alert", "codex isn't installed on this machine", "Setup guide", null],
    ["model_unavailable", "alert", "gpt-5 isn't available right now", "View available models", null],
    ["worker_only_model", "alert", "Model unavailable on chat machine", "Choose chat model", null],
    ["offline", "alert", "codex isn't reachable on this machine", "Check again", null],
    ["unknown", "status", "Checking connection and model", "Check again", null],
    ["cross_provider_unsupported", "alert", "This host can't answer one reply on another provider yet", "Bot settings", null],
  ])("%s: one verified cause with its one action, and nothing changes the bot or its thread", async (reason, role, title, label) => {
    const card = makeBotCard("t-bot-1");
    const { transport, host } = mountBot(card, { onOpenBotSettings: vi.fn() });
    await hostStatus(transport, { botModelPolicy: true });
    await emitLines(transport, "t-bot-1", refusedRun({ reason, selection: SELECTION }));
    const d = dock(host);
    expect(d).not.toBeNull();
    expect(d?.getAttribute("data-variant")).toBe(reason);
    expect(d?.getAttribute("role")).toBe(role);
    expect(d?.getAttribute("aria-live")).toBe("polite");
    expect(d?.querySelector("[data-model-dock-title]")?.textContent).toBe(title);
    expect(primary(host)?.textContent).toBe(label);
    if (reason === "worker_only_model") expect(d?.textContent).toContain("available on workers");
    expect(mutations(transport.sent)).toEqual([]);
  });

  it("Sign in opens the provider's settings with the bot to return to", async () => {
    const onOpenProviderSettings = vi.fn();
    const { transport, host } = mountBot(makeBotCard("t-bot-1"), { onOpenProviderSettings });
    await hostStatus(transport, { botModelPolicy: true });
    await emitLines(transport, "t-bot-1", refusedRun({ reason: "unauthenticated", selection: SELECTION }));
    act(() => primary(host)?.click());
    expect(onOpenProviderSettings).toHaveBeenCalledWith("codex");
  });

  it("Use for this reply drops the held input and sends it once with send_input.modelOverride under a new clientRequestId", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await hostStatus(transport, { botModelPolicy: true });
    await emitLines(transport, "t-bot-1", refusedRun({
      reason: "options_unsupported",
      selection: { instanceId: "codex", model: "gpt-5", options: [{ id: "reasoningEffort", value: "xhigh" }] },
      unsupportedOptions: ["reasoningEffort"],
    }));
    expect(dock(host)?.querySelector("[data-model-dock-title]")?.textContent).toBe("gpt-5 doesn't support reasoningEffort");
    expect(primary(host)?.textContent).toBe("Use for this reply");
    expect(secondary(host)?.textContent).toBe("View available models");
    act(() => primary(host)?.click());
    const resolve = transport.sent.find((f) => f.type === "resolve_request");
    expect(resolve).toMatchObject({ type: "resolve_request", threadId: "t-bot-1", requestId: "rq-1", outcome: "dropped" });
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    transport.emit({ type: "command_result", reqId: (resolve as { reqId: string }).reqId, ok: true } as HostFrame);
    await flush();
    const sends = transport.sent.filter((f) => f.type === "send_input");
    expect(sends).toHaveLength(1);
    expect(sends[0]).toMatchObject({ threadId: "t-bot-1", text: "Summarize the PR", modelOverride: { selection: { instanceId: "codex", model: "gpt-5" } } });
    expect((sends[0] as unknown as { modelOverride: Record<string, unknown> }).modelOverride).not.toHaveProperty("consent");
    expect((sends[0] as { clientRequestId: string }).clientRequestId).not.toBe("c-original");
    expect(mutations(transport.sent)).toEqual([]);
  });

  it("a held input whose line is not loaded keeps the hold: no one-reply resend of a subset", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await hostStatus(transport, { botModelPolicy: true });
    const lines: Array<Record<string, unknown>> = refusedRun({ reason: "options_unsupported", selection: { ...SELECTION, options: [{ id: "reasoningEffort", value: "xhigh" }] }, unsupportedOptions: ["reasoningEffort"] });
    lines[1] = { ...lines[1], inputIds: ["in-1", "in-older-page"] };
    await emitLines(transport, "t-bot-1", lines);
    expect(primary(host)?.textContent).toBe("View available models");
    expect(host.textContent).not.toContain("Use for this reply");
  });

  it("a refused send still in the outbox with an unverified model gets Check again, which sends it anew", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await hostStatus(transport, { botModelPolicy: true });
    await emitLines(transport, "t-bot-1", []);
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message GOAT"]');
    paste(textbox!, "Status?");
    await act(async () => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    const first = transport.sent.filter((f) => f.type === "send_input").at(-1) as { reqId: string; clientRequestId: string };
    act(() => {
      transport.emit({ type: "command_result", reqId: first.reqId, ok: false, error: { code: "unavailable", reason: "not_available", message: "not verified", retryable: false, details: { reason: "unknown", selection: SELECTION } } } as unknown as HostFrame);
    });
    await flush();
    expect(dock(host)?.getAttribute("data-variant")).toBe("unknown");
    act(() => primary(host)?.click());
    await flush();
    const sends = transport.sent.filter((f) => f.type === "send_input") as Array<{ clientRequestId: string; text: string }>;
    expect(sends).toHaveLength(2);
    expect(sends[1]).toMatchObject({ text: "Status?" });
    expect(sends[1]?.clientRequestId).not.toBe(first.clientRequestId);
  });

  it("without host_status.botModelPolicy the dock never offers a one-reply model and sends no modelOverride", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await hostStatus(transport, {});
    await emitLines(transport, "t-bot-1", refusedRun({ reason: "options_unsupported", selection: { ...SELECTION, options: [{ id: "reasoningEffort", value: "xhigh" }] }, unsupportedOptions: ["reasoningEffort"] }));
    expect(primary(host)?.textContent).toBe("View available models");
    expect(host.textContent).not.toContain("Use for this reply");
    act(() => primary(host)?.click());
    await flush();
    expect(transport.sent.some((f) => f.type === "send_input" && "modelOverride" in f)).toBe(false);
    expect(transport.sent.some((f) => f.type === "resolve_request")).toBe(false);
  });

  it("writes the last check in the interface language and the 24-hour clock when the person chose it", async () => {
    using _settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    try {
      const machine = { nodeId: "n-studio", name: "mac-studio" };
      const { transport, host } = mountBot(makeBotCard("t-scout", { botId: "scout", title: "Scout", machine } as Partial<ThreadCard>));
      answerOpens(transport);
      await hostStatus(transport, { botModelPolicy: true });
      const fleetSub = transport.sent.find((f) => f.type === "subscribe_fleet") as { subId: string };
      const lastSeenAt = new Date(2026, 10, 30, 15, 5).toISOString();
      act(() => {
        transport.emit({ type: "fleet", subId: fleetSub.subId, snapshot: { machines: [{ status: { machine, state: "offline", lastSeenAt } }] } } as unknown as HostFrame);
      });
      expect(dock(host)?.querySelector("[data-model-dock-title]")?.textContent).toContain("11월 30일 15:05");
    } finally {
      setWebLocaleForTest(null);
    }
  });

  it("B3: a member bot's pinned machine offline shows the machine, its last check and Reconnect machine; the draft is held", async () => {
    const machine = { nodeId: "n-studio", name: "mac-studio" };
    const card = makeBotCard("t-scout", { botId: "scout", title: "Scout", machine } as Partial<ThreadCard>);
    const { transport, host } = mountBot(card);
    // Opening the chat of a bot on another machine opens that machine's link once, like any remote thread.
    answerOpens(transport);
    await hostStatus(transport, { botModelPolicy: true });
    const fleetSub = transport.sent.find((f) => f.type === "subscribe_fleet");
    expect(fleetSub).toBeDefined();
    act(() => {
      transport.emit({ type: "fleet", subId: (fleetSub as { subId: string }).subId, snapshot: { machines: [{ status: { machine, state: "offline", lastSeenAt: "2026-11-30T09:15:00Z" } }] } } as unknown as HostFrame);
    });
    const d = dock(host);
    expect(d?.getAttribute("data-variant")).toBe("machine_offline");
    expect(d?.querySelector("[data-model-dock-title]")?.textContent).toMatch(/^mac-studio offline · last checked .+/);
    expect(primary(host)?.textContent).toBe("Reconnect machine");
    expect(host.textContent).not.toMatch(/move|migrat/i);
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message Scout"]');
    paste(textbox!, "Hold on");
    act(() => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    expect(textbox!.textContent).toContain("Hold on");
    act(() => primary(host)?.click());
    expect(transport.sent.filter((f) => f.type === "open_machine").at(-1)).toMatchObject({ machine });
    // While it reconnects the dock checks (role=status) and still holds the draft; it never promises a send.
    const checking = dock(host);
    expect(checking?.getAttribute("data-variant")).toBe("checking");
    expect(checking?.getAttribute("role")).toBe("status");
    expect(checking?.querySelector("[data-model-dock-title]")?.textContent).toBe("Checking connection and model");
    act(() => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    expect(textbox!.textContent).toContain("Hold on");
    expect(host.textContent).not.toMatch(/send(s)? (it )?(automatically|when it reconnects)/i);
  });

  it("a machine with no fleet word yet is not guessed offline", async () => {
    const machine = { nodeId: "n-studio", name: "mac-studio" };
    const { transport, host } = mountBot(makeBotCard("t-scout", { botId: "scout", machine } as Partial<ThreadCard>));
    answerOpens(transport);
    await flush();
    expect(dock(host)).toBeNull();
  });

  it("#4778: a pinned machine switched Off here says switched off, points at Settings > Machines and offers no Reconnect", async () => {
    const machine = { nodeId: "n-studio", name: "mac-studio" };
    const { transport, host } = mountBot(makeBotCard("t-scout", { botId: "scout", title: "Scout", machine } as Partial<ThreadCard>));
    answerOpens(transport);
    const opensBefore = transport.sent.filter((f) => f.type === "open_machine").length;
    await hostStatus(transport, { botModelPolicy: true });
    const fleetSub = transport.sent.find((f) => f.type === "subscribe_fleet") as { subId: string };
    act(() => {
      // Pen still sees it (presence online), but this host keeps no link to it.
      transport.emit({ type: "fleet", subId: fleetSub.subId, snapshot: { machines: [{ status: { machine, state: "online", enabled: false, lastSeenAt: "2026-11-30T09:15:00Z" } }] } } as unknown as HostFrame);
    });
    const d = dock(host);
    expect(d?.hasAttribute("data-switched-off")).toBe(true);
    expect(d?.querySelector("[data-model-dock-title]")?.textContent).toBe("mac-studio is switched off");
    expect(d?.querySelector("[data-model-dock-detail]")?.textContent).toContain("Settings > Machines");
    expect(host.textContent).not.toMatch(/offline|Reconnect machine/);
    expect(primary(host)).toBeNull();
    // The draft stays in the box: nothing goes out to a machine switched Off.
    const textbox = host.querySelector<HTMLElement>('[role="textbox"][aria-label="Message Scout"]');
    paste(textbox!, "Hold on");
    act(() => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    // The person's Enter neither sends nor dials the machine (only the view's own open on mount went out).
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    expect(transport.sent.filter((f) => f.type === "open_machine")).toHaveLength(opensBefore);
    expect(textbox!.textContent).toContain("Hold on");
  });
});

describe("reply execution caption (S5c-C2)", () => {
  const accepted = (execution: Record<string, unknown>) => [
    { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "hi", clientRequestId: "c1" },
    { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null },
    { type: "run.accepted", runId: "r-1", engineTurnRef: "turn-1", actualExecution: execution },
    { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem("t-bot-1", "r-1", "m-1", AT(4), { type: "assistant_message", messageId: "m-1", text: "Done.", streaming: false }) },
    { type: "run.finished", runId: "r-1", outcome: "completed" },
  ];
  const base = {
    requested: { instanceId: "codex", model: "gpt-5-pro" },
    provider: { status: "confirmed", value: "codex" },
    model: { status: "unknown" },
    options: { status: "unknown" },
    machine: { status: "confirmed", value: "n-studio" },
  };

  it("shows only confirmed facts: the provider and machine, never the requested model while the model is unknown", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await emitLines(transport, "t-bot-1", accepted({ ...base, fallbackReason: { kind: "approved_fallback", defaultSelection: { instanceId: "codex", model: "gpt-5" } } }));
    const caption = host.querySelector("[data-reply-execution]");
    expect(caption?.textContent).toBe("codex · n-studio · Backup model");
    expect(host.textContent).not.toContain("gpt-5-pro");
    expect(caption?.getAttribute("aria-label")).toBe("Ran on: codex · n-studio · Backup model");
  });

  it("names a driver-confirmed model and marks a one-reply override", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await emitLines(transport, "t-bot-1", accepted({ ...base, model: { status: "confirmed", value: "gpt-5-mini" }, fallbackReason: { kind: "reply_override", defaultSelection: { instanceId: "codex", model: "gpt-5" } } }));
    expect(host.querySelector("[data-reply-execution]")?.textContent).toBe("gpt-5-mini · n-studio · This reply only");
  });

  it("a host without the policy writes no actualExecution and no caption shows", async () => {
    const { transport, host } = mountBot(makeBotCard("t-bot-1"));
    await emitLines(transport, "t-bot-1", accepted(undefined as never).map((l) => (l.type === "run.accepted" ? { type: "run.accepted", runId: "r-1", engineTurnRef: "turn-1" } : l)));
    expect(host.textContent).toContain("Done.");
    expect(host.querySelector("[data-reply-execution]")).toBeNull();
  });
});



