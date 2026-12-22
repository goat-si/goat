// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider, ScopedProviderEntries } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { setProvidersOpener } from "../providers/navigation.ts";
import { beforeAll, afterEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { BotChat } from "../app/BotChat.tsx";
import { observeFreshIdentity } from "../onboarding/freshIdentitySignal.ts";
import { readWelcomeSettings, watchWelcomeSettings } from "../onboarding/welcomeSettings.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const zeroRect = () => new DOMRect(0, 0, 0, 0);
Range.prototype.getClientRects ??= (() => [zeroRect()]) as unknown as Range["getClientRects"];
Range.prototype.getBoundingClientRect ??= zeroRect;
const textGeometry = Text.prototype as unknown as { getClientRects?: () => DOMRectList; getBoundingClientRect?: () => DOMRect };
textGeometry.getClientRects ??= (() => [zeroRect()]) as unknown as () => DOMRectList;
textGeometry.getBoundingClientRect ??= zeroRect;

import { botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

vi.mock("../onboarding/welcomeSettings.ts", () => ({
  readWelcomeSettings: vi.fn(async () => ({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false } })),
  watchWelcomeSettings: vi.fn(() => () => {}),
}));
// Every harness card is the bot "main": drop the remembered pending choice between tests.
afterEach(() => { window.localStorage.clear(); });

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("fresh main bot with no chosen model", () => {
  afterEach(() => { document.body.innerHTML = ""; });
  it("shows an empty model picker instead of the host seed", async () => {
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-model");
    const { client } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("Choose a model");
    view.unmount(); client.close(); restore();
  });
  it("retains a starter draft and opens the picker on Enter", async () => {
    const restore = installTimelineDomShims();
    setProvidersOpener(() => {}); // As the main window does: the picker offers Add a provider only where Settings can open.
    const card = makeBotCard("welcome-draft");
    const { client, transport } = connectedClient(card);
    // A fresh host with no provider on sends an empty provider list (#5664).
    const view = mountWithHost(client, createElement(ScopedProviderEntries, { entries: [], children: createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }) }));
    await act(async () => {
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } });
      await Promise.resolve();
    });
    const starter = view.host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]");
    expect(starter).not.toBeNull();
    await act(async () => { starter!.click(); await Promise.resolve(); });
    const textbox = view.host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    const draft = textbox.textContent;
    expect(draft?.trim()).toBeTruthy();
    await act(async () => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(textbox.textContent).toBe(draft);
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();
    // #5664: with no provider set up, the picker Send opened says one is needed and offers to add one; it is not an
    // empty Favorites list.
    const panel = document.querySelector<HTMLElement>("[data-model-panel] [data-no-providers]");
    expect(panel?.textContent).toContain("Add a provider to start");
    expect(panel?.querySelector("[data-no-providers-add]")?.textContent).toBe("Add a provider");
    expect(document.querySelector("[data-model-panel]")?.textContent).not.toContain("Star a model to keep it here.");
    view.unmount(); client.close(); restore();
    setProvidersOpener(null);
  });

});


describe("explicit composer selection", () => {
  it.each([
    ["Codex · Personal", "GPT-6.1 Sol", "codex", "gpt-6.1-sol"],
    ["OpenCode", "GPT-5 (OpenAI)", "opencode", "openai/gpt-5"],
  ])("saves %s and holds the draft while the host applies it", async (provider, model, instanceId, slug) => {
    const restore = installTimelineDomShims();
    const base = makeBotCard("welcome-pick");
    const card = { ...base, engine: { ...base.engine, modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } } };
    const { client, transport } = connectedClient(card);
    const entries = demoProviderEntries("2026-12-05T00:00:00Z");
    const port = { subscribe: (listener: (value: typeof entries) => void) => { listener(entries); return () => {}; }, onRefused: () => () => {}, watchState: () => () => {}, call: vi.fn() } as unknown as HostProviderPort;
    const host = document.createElement("div"); document.body.appendChild(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ProvidersProvider port={port}><BotChat bot={botRow(card)} onOpenTask={vi.fn()} /></ProvidersProvider></HostProvider>);
      await Promise.resolve();
    });
    await act(async () => { transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } }); await Promise.resolve(); });
    await act(async () => { host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]")!.click(); await Promise.resolve(); });
    const editor = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    const draft = editor.textContent;
    expect(draft?.trim()).toBeTruthy();
    await act(async () => { host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!.click(); await Promise.resolve(); });
    const providerButton = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === provider);
    expect(providerButton).toBeTruthy();
    await act(async () => { providerButton!.click(); await Promise.resolve(); });
    const row = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) => b.textContent?.includes(model));
    expect(row).toBeTruthy();
    await act(async () => { row!.click(); await Promise.resolve(); });
    const update = transport.sent.find((f) => f.type === "update_bot");
    expect(update).toMatchObject({ type: "update_bot", botId: "main", defaultModelSelection: { instanceId, model: slug } });
    await act(async () => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(editor.textContent).toBe(draft);
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    if (update?.type === "update_bot") await act(async () => { transport.emit({ type: "command_result", reqId: update.reqId, ok: true, value: {} }); await Promise.resolve(); });
    await act(async () => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
    const listener = [...vi.mocked(watchWelcomeSettings).mock.calls].reverse().find(([watched]) => watched === client)?.[1];
    expect(listener).toBeTruthy();
    await act(async () => { listener!({ onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false, defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } }); await Promise.resolve(); });
    expect(transport.sent.filter((f) => f.type === "update_bot")).toHaveLength(1);
    act(() => root.unmount()); host.remove(); client.close();
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: true } });
    const reloadedCard = { ...card, engine: { ...card.engine, modelSelection: { instanceId, model: slug } } };
    const reloaded = connectedClient(reloadedCard);
    const reloadedView = mountWithHost(reloaded.client, createElement(BotChat, { bot: botRow(reloadedCard), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(reloadedView.host.textContent).toContain(slug);
    expect(reloaded.transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    reloadedView.unmount(); reloaded.client.close(); restore();
  });
});


describe("settings read recovery", () => {
  it("retries after reconnect and preserves a legacy bot model", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: false, error: "offline", unsupported: false }).mockResolvedValueOnce({ ok: true, value: {} });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-reconnect");
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("offline");
    await act(async () => { transport.setState("closed"); await Promise.resolve(); });
    await act(async () => { transport.setState("open"); await Promise.resolve(); });
    expect(view.host.textContent).toContain("gpt-5");
    expect(transport.sent.filter((f) => f.type === "update_bot")).toHaveLength(0);
    view.unmount(); client.close(); restore();
  });
});

describe("onboarding choice", () => {
  it("shows the saved choice without writing, then applies it on Send before dispatch", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false, defaultModelSelection: { instanceId: "opencode", model: "openai/gpt-5" } } });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-default");
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } }); await Promise.resolve(); });
    expect(view.host.textContent).toContain("openai/gpt-5");
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    await act(async () => { view.host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]")!.click(); await Promise.resolve(); });
    const editor = view.host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    const draft = editor.textContent;
    await act(async () => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    expect(view.host.textContent).toContain("Use opencode · openai/gpt-5 for this conversation?");
    await act(async () => { [...view.host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Use model")!.click(); await Promise.resolve(); });
    const update = transport.sent.find((f) => f.type === "update_bot");
    expect(update).toMatchObject({ botId: "main", defaultModelSelection: { instanceId: "opencode", model: "openai/gpt-5" } });
    expect(editor.textContent).toBe(draft);
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    if (update?.type === "update_bot") await act(async () => { transport.emit({ type: "command_result", reqId: update.reqId, ok: true, value: {} }); await Promise.resolve(); });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
    view.unmount(); client.close(); restore();
  });

  it("keeps edits made while the confirmed model is being applied", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false, defaultModelSelection: { instanceId: "opencode", model: "openai/gpt-5" } } });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-edited");
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } }); await Promise.resolve(); });
    await act(async () => { view.host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]")!.click(); await Promise.resolve(); });
    const editor = view.host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    await act(async () => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    await act(async () => { [...view.host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Use model")!.click(); await Promise.resolve(); });
    const update = transport.sent.find((f) => f.type === "update_bot");
    const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(paste, "clipboardData", { value: { getData: (kind: string) => kind === "text/plain" ? "additional detail" : "", files: [], items: [], types: ["text/plain"] } });
    await act(async () => { editor.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true })); editor.dispatchEvent(paste); await Promise.resolve(); });
    expect(editor.textContent).toContain("additional detail");
    if (update?.type === "update_bot") await act(async () => { transport.emit({ type: "command_result", reqId: update.reqId, ok: true, value: {} }); await Promise.resolve(); });
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    expect(editor.textContent).toContain("additional detail");
    view.unmount(); client.close(); restore();
  });

  it("two windows with stale settings never write merely by opening", async () => {
    const stale = { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false, defaultModelSelection: { instanceId: "opencode", model: "openai/gpt-5" } };
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: stale }).mockResolvedValueOnce({ ok: true, value: stale });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-stale");
    const first = connectedClient(card); const second = connectedClient(card);
    const one = mountWithHost(first.client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(first.transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    await act(async () => { void first.client.command({ type: "update_bot", botId: "main", defaultModelSelection: { instanceId: "codex", model: "person-picked" } }); await Promise.resolve(); });
    const manual = first.transport.sent.find((f) => f.type === "update_bot")!;
    if (manual.type === "update_bot") await act(async () => { first.transport.emit({ type: "command_result", reqId: manual.reqId, ok: true, value: {} }); await Promise.resolve(); });
    const two = mountWithHost(second.client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(first.transport.sent.filter((f) => f.type === "update_bot")).toHaveLength(1);
    expect(second.transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    one.unmount(); two.unmount(); first.client.close(); second.client.close(); restore();
  });
});

describe("model gate scope", () => {
  it.each(["member", "remote"])("does not read welcome settings for a %s bot", async (scope) => {
    const restore = installTimelineDomShims();
    const base = makeBotCard("welcome-scope");
    const card = scope === "remote" ? { ...base, machine: { nodeId: "other", name: "Other" } } : base;
    const { client } = connectedClient(card);
    const row = { ...botRow(card), role: scope === "member" ? "member" as const : "main" as const };
    const before = vi.mocked(readWelcomeSettings).mock.calls.length;
    const view = mountWithHost(client, createElement(BotChat, { bot: row, onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(vi.mocked(readWelcomeSettings).mock.calls.length).toBe(before);
    view.unmount(); client.close(); restore();
  });
});

describe("retry settings without reconnecting", () => {
  it.each([
    ["legacy", {}, "gpt-5"],
    ["skipped", { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false }, "Choose a model"],
  ])("retries a failed read and restores %s", async (_name, settings, expected) => {
    let resolveRead!: (result: Awaited<ReturnType<typeof readWelcomeSettings>>) => void;
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: false, error: "Read failed", unsupported: false }).mockImplementationOnce(() => new Promise((resolve) => { resolveRead = resolve; }));
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-retry");
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("Read failed");
    const retry = [...view.host.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Retry");
    expect(retry).toBeTruthy();
    await act(async () => { retry!.click(); await Promise.resolve(); });
    expect(view.host.textContent).not.toContain("gpt-5");
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    await act(async () => { resolveRead({ ok: true, value: settings }); await Promise.resolve(); });
    expect(view.host.textContent).toContain(expected);
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
});

describe("fresh identity before welcome completion", () => {
  it.each([
    ["sends at once for a person with no welcome in progress", false, 1],
    ["holds the draft when this machine is still unnamed", true, 0],
  ])("while the settings read is pending, %s", async (_name, fresh, sends) => {
    vi.mocked(readWelcomeSettings).mockImplementationOnce(() => new Promise(() => {}));
    const restore = installTimelineDomShims();
    const card = makeBotCard(`welcome-pending-${String(fresh)}`);
    const { client, transport } = connectedClient(card);
    if (fresh) observeFreshIdentity(client, true);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => {
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } });
      await Promise.resolve();
    });
    const starter = view.host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]");
    await act(async () => { starter!.click(); await Promise.resolve(); });
    const textbox = view.host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    await act(async () => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(sends);
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
  it("after a reload with a choice still owed, a send typed before settings answer is held", async () => {
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-reload");
    const first = connectedClient(card);
    const before = mountWithHost(first.client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(before.host.textContent).toContain("Choose a model");
    before.unmount(); first.client.close();
    vi.mocked(readWelcomeSettings).mockImplementationOnce(() => new Promise(() => {}));
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => {
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: card.id, cursor: { epoch: "e1", seq: 0 } });
      await Promise.resolve();
    });
    const starter = view.host.querySelector<HTMLButtonElement>("[data-bot-starter-chip]");
    await act(async () => { starter!.click(); await Promise.resolve(); });
    const textbox = view.host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]')!;
    await act(async () => { textbox.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); await Promise.resolve(); });
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
  it("keeps the main model unchosen after dismiss and temporary identity failure", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: { mainBotModelChosenByPerson: false } });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-dismissed");
    const { client, transport } = connectedClient(card);
    observeFreshIdentity(client, true);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("Choose a model");
    expect(view.host.textContent).not.toContain("gpt-5");
    await act(async () => { observeFreshIdentity(client, null); await Promise.resolve(); });
    expect(view.host.textContent).toContain("Choose a model");
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
  it("treats a persisted start marker as fresh without a completion timestamp", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: true, value: { onboardingStartedAt: "2026-12-05", mainBotModelChosenByPerson: false } });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-started");
    const { client, transport } = connectedClient(card);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("Choose a model");
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
  it("asks for a model on a host without client settings while the machine is unnamed, then follows the J0 save", async () => {
    vi.mocked(readWelcomeSettings).mockResolvedValueOnce({ ok: false, error: "unknown command", unsupported: true });
    const restore = installTimelineDomShims();
    const card = makeBotCard("welcome-old-host");
    const { client, transport } = connectedClient(card);
    observeFreshIdentity(client, true);
    const view = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    await act(async () => { await Promise.resolve(); });
    expect(view.host.textContent).toContain("Choose a model");
    expect(view.host.querySelector('[role="alert"]')?.textContent ?? "").not.toContain("Could not change the model");
    await act(async () => { observeFreshIdentity(client, false); await Promise.resolve(); });
    expect(view.host.textContent).not.toContain("Choose a model");
    expect(transport.sent.some((f) => f.type === "update_bot")).toBe(false);
    view.unmount(); client.close(); restore();
  });
});
