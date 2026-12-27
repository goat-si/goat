// @vitest-environment jsdom
// Settings > Bots (S2e): bot picker, the seven cards, the state matrix and lifecycle guards, against the demo host.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotProfile } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { FakeHost, type FakeWorld } from "../../host/fakeHost.ts";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../../host/wire.ts";
import * as welcomeSettings from "../../onboarding/welcomeSettings.ts";
import { BotSettingsMain } from "../../providers/BotSettings.tsx";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import { readShowBotConversationsInThreads, SHOW_BOT_CONVERSATIONS_KEY } from "./botThreadsVisibility.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origMatchMedia = window.matchMedia;
const origRO = globalThis.ResizeObserver;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;

function card(id: string, botId: string, title: string, archivedAt: string | null = null): ThreadCard {
  return {
    id, kind: "bot", title, projectId: null, botId, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup", archivedAt, updatedAt: "2026-12-01T10:00:00.000Z", epoch: "e1", appliedSeq: 0, cardSeq: 1,
  } as ThreadCard;
}

const MAIN: BotProfile = { botId: "main", name: "GOAT", purpose: "Chief of staff", face: { shape: "squircle", color: "goat", goat: true }, role: "main", sessionThreadId: "t-main", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } };
const SCOUT: BotProfile = { botId: "scout", name: "Scout", purpose: "Finds things", face: { shape: "round", color: "slate", goat: false }, role: "member", sessionThreadId: "t-scout", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, instructions: "Be brief." };
const OLD: BotProfile = { botId: "old", name: "Old Helper", purpose: "Retired", face: { shape: "round", color: "clay", goat: false }, role: "member", sessionThreadId: "t-old", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, archivedAt: "2026-11-30T10:00:00.000Z" };

function world(): FakeWorld {
  return {
    epoch: "e1",
    bots: [{ ...SCOUT }, { ...MAIN }, { ...OLD }],
    threads: {
      "t-main": { card: card("t-main", "main", "GOAT"), lines: [] },
      "t-scout": { card: card("t-scout", "scout", "Scout"), lines: [] },
      "t-old": { card: card("t-old", "old", "Old Helper", OLD.archivedAt ?? null), lines: [] },
    },
  };
}

function makePort(entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined),
  } as unknown as HostProviderPort;
}

async function flush(times = 6) {
  await act(async () => {
    for (let i = 0; i < times; i++) await new Promise((r) => setTimeout(r, 0));
  });
}

function mount(transport: Transport, props: Partial<Parameters<typeof BotSettingsMain>[0]> = {}) {
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const onSelectBot = vi.fn();
  const onOpenSettings = vi.fn();
  const onBotDeleted = vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const renderWith = (botId: string | null) => act(() => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ProvidersProvider port={makePort(demoProviderEntries("2026-12-01T10:00:00.000Z"))}>
        <BotSettingsMain onSelectBot={onSelectBot} onOpenSettings={onOpenSettings} onBotDeleted={onBotDeleted} {...props} botId={botId} />
      </ProvidersProvider>
    </HostProvider>,
  ));
  renderWith(props.botId ?? null);
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return { host, client, onSelectBot, onOpenSettings, onBotDeleted, rerender: renderWith, away: () => act(() => root.render(null)) };
}

async function mountFake(botId: string | null = null) {
  const fake = new FakeHost(world(), { latency: 0, now: () => "2026-12-01T10:01:00.000Z" });
  const sent: ClientFrame[] = [];
  const origSend = fake.send.bind(fake);
  vi.spyOn(fake, "send").mockImplementation((frame: ClientFrame) => { sent.push(frame); return origSend(frame); });
  const mounted = mount(fake, { botId });
  await flush();
  return { ...mounted, fake, sent };
}

const commands = (sent: ClientFrame[], type: string) => sent.filter((f) => f.type === type);
const button = (root: ParentNode, name: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name) ?? null;
const cardOf = (host: HTMLElement, name: string) => host.querySelector<HTMLElement>('section[aria-label="' + name + '"]');

function setValue(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

class ManualTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
  cardsSub(): string { const f = this.sent.find((x) => x.type === "subscribe_cards"); return f && f.type === "subscribe_cards" ? f.subId : ""; }
}

beforeEach(() => {
  document.body.innerHTML = "";
  window.localStorage.clear();
  HTMLElement.prototype.scrollIntoView = vi.fn();
  // The host store wakes React on animation frames; run them at once.
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  window.matchMedia = vi.fn((query: string) => ({ matches: false, media: query, onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(), addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(() => false) })) as unknown as typeof window.matchMedia;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  window.matchMedia = origMatchMedia;
  globalThis.ResizeObserver = origRO;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  vi.restoreAllMocks();
});

describe("Settings > Bots picker", () => {
  it("lists the main bot first with a Main badge, then active members, and folds archived bots", async () => {
    const { host, onSelectBot } = await mountFake();
    expect(host.querySelector("h1")?.textContent).toBe("Bots");
    expect(button(host, "New bot")).not.toBeNull();
    const picker = host.querySelector<HTMLElement>('nav[aria-label="Bots"]')!;
    const rows = [...picker.querySelectorAll<HTMLButtonElement>("button[data-bot-id]")].map((b) => b.dataset.botId);
    expect(rows).toEqual(["main", "scout"]);
    expect(picker.querySelector('[data-bot-id="main"]')?.textContent).toContain("Main");
    expect(picker.querySelector('[data-bot-id="main"]')?.getAttribute("aria-current")).toBe("true");
    const archived = button(picker, "Archived (1)")!;
    expect(archived.getAttribute("aria-expanded")).toBe("false");
    act(() => archived.click());
    expect(picker.querySelector('[data-bot-id="old"]')).not.toBeNull();
    act(() => picker.querySelector<HTMLButtonElement>('[data-bot-id="scout"]')!.click());
    expect(onSelectBot).toHaveBeenCalledWith("scout");
  });

  it("renders the page from the catalog in Korean and back in English (language switch)", async () => {
    await loadWebLocale("ko");
    try {
      act(() => setWebLocaleForTest("ko"));
      const { host } = await mountFake();
      expect(host.querySelector("h1")?.textContent).toBe("봇");
      expect(button(host, "새 봇")).not.toBeNull();
      const picker = host.querySelector<HTMLElement>('nav[aria-label="봇"]')!;
      expect(picker.querySelector('[data-bot-id="main"] [data-main-badge]')?.textContent).toBe("메인");
      expect(button(picker, "보관됨 (1)")).not.toBeNull();
      expect(cardOf(host, "지침")).not.toBeNull();
      expect(cardOf(host, "수명 주기")?.textContent).toContain("메인 봇이라 보관하거나 삭제할 수 없어요.");
      act(() => setWebLocaleForTest("en"));
      expect(host.querySelector("h1")?.textContent).toBe("Bots");
      expect(button(picker, "Archived (1)")).not.toBeNull();
    } finally {
      act(() => setWebLocaleForTest(null));
    }
  });

  it("falls back to the main bot when the botId is unknown or gone", async () => {
    const { host } = await mountFake("deleted-bot");
    expect(host.querySelector<HTMLInputElement>('input[aria-label="Name"]')?.value).toBe("GOAT");
    expect(host.querySelector('[data-bot-id="main"]')?.getAttribute("aria-current")).toBe("true");
  });

  it("shows a skeleton while bots load, never an empty list", () => {
    const transport = new ManualTransport();
    const { host } = mount(transport);
    const busy = host.querySelector('[aria-busy="true"]');
    expect(busy).not.toBeNull();
    expect(host.textContent).not.toMatch(/No bots/i);
    expect(host.querySelector('input[aria-label="Name"]')).toBeNull();
  });
});

describe("Settings > Bots identity, instructions and memory", () => {
  it("saves the bot runtime mode and updates its session card", async () => {
    const { host, sent, client } = await mountFake("scout");
    const select = host.querySelector<HTMLSelectElement>('select[aria-label="Runtime mode"]')!;
    expect(select.value).toBe("full-access");
    act(() => { select.value = "auto"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await flush();
    expect(commands(sent, "update_bot")).toContainEqual(expect.objectContaining({ botId: "scout", runtimeMode: "auto" }));
    expect(client.getSnapshot().state.bots.scout?.runtimeMode).toBe("auto");
    expect(client.getSnapshot().state.cards["t-scout"]?.engine.runtimeMode).toBe("auto");
    await act(async () => { await client.command({ type: "change_thread", threadId: "t-scout", runtimeMode: "approval-required" }); });
    await flush();
    expect(client.getSnapshot().state.bots.scout?.runtimeMode).toBe("approval-required");
    expect(client.getSnapshot().state.cards["t-scout"]?.engine.runtimeMode).toBe("approval-required");
  });
  it("defaults finalConfirm to off and sends update_bot when toggled", async () => {
    const { host, sent } = await mountFake("scout");
    const toggle = host.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Final confirmation before external actions"]')!;
    expect(toggle).not.toBeNull();
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await act(async () => { toggle.click(); });
    await flush();
    expect(commands(sent, "update_bot")).toContainEqual(
      expect.objectContaining({ type: "update_bot", botId: "scout", finalConfirm: true }),
    );
  });
  it("saves only changed identity fields with update_bot and keeps member faces goat:false", async () => {
    const { host, sent } = await mountFake("scout");
    const identity = cardOf(host, "Identity")!;
    const save = button(identity, "Save")!;
    expect(save.disabled).toBe(true);
    expect(button(identity, "Discard")!.disabled).toBe(true);
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Prime"));
    act(() => button(identity, "Color Clay")!.click());
    expect(save.disabled).toBe(false);
    await act(async () => { save.click(); });
    await flush();
    expect(commands(sent, "update_bot")).toEqual([
      expect.objectContaining({ type: "update_bot", botId: "scout", name: "Scout Prime", face: { shape: "round", color: "clay", goat: false } }),
    ]);
    expect(commands(sent, "update_bot")[0]).not.toHaveProperty("purpose");
    expect(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("Scout Prime");
    expect(button(identity, "Save")!.disabled).toBe(true);
  });

  it("refuses an empty name and discards drafts", async () => {
    const { host, sent } = await mountFake("scout");
    const identity = cardOf(host, "Identity")!;
    const name = identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
    act(() => setValue(name, "   "));
    expect(button(identity, "Save")!.disabled).toBe(true);
    expect(identity.querySelector('[role="alert"]')?.textContent).toBe("Give the bot a name.");
    act(() => button(identity, "Discard")!.click());
    expect(name.value).toBe("Scout");
    expect(commands(sent, "update_bot")).toHaveLength(0);
  });

  it("allows editing the main bot's face with animated presets, AI generation, and upload", async () => {
    const { host, sent } = await mountFake("main");
    const identity = cardOf(host, "Identity")!;
    expect(identity.querySelector('button[data-shape="goat"]')).not.toBeNull();
    expect(identity.querySelector('button[data-shape="cat"]')).not.toBeNull();
    expect(identity.querySelector('button[data-face-tab="generate"]')).not.toBeNull();
    expect(identity.querySelector('button[data-face-tab="upload"]')).not.toBeNull();
    act(() => identity.querySelector<HTMLButtonElement>('button[data-shape="cat"]')!.click());
    await act(async () => { button(identity, "Save")!.click(); });
    await flush();
    expect(commands(sent, "update_bot")).toEqual([
      expect.objectContaining({ botId: "main", face: expect.objectContaining({ shape: "cat" }) }),
    ]);
  });

  it("highlights the active color swatch and renders the hex fill when a bot stores its face color as hex", () => {
    const transport = new ManualTransport();
    const { host } = mount(transport, { botId: "scout" });
    const subId = transport.cardsSub();
    act(() => {
      transport.emit({ type: "bot_changed", subId, bot: MAIN });
      transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, face: { shape: "round", color: "#d6a23f", goat: false } } });
      transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 1 } });
    });
    const identity = cardOf(host, "Identity")!;
    expect(identity.querySelector<HTMLButtonElement>('button[data-color="wheat"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(identity.querySelector<HTMLButtonElement>('button[data-color="zinc"]')?.getAttribute("aria-pressed")).toBe("false");
    expect(identity.querySelector<SVGPathElement>('[data-part="body"]')?.getAttribute("fill")).toBe("#D6A23F");
  });

  it("saves instructions, clears them with an empty string and guards the 16,384 limits", async () => {
    const { host, sent } = await mountFake("scout");
    const card = cardOf(host, "Instructions")!;
    const area = card.querySelector<HTMLTextAreaElement>('textarea[aria-label="Instructions"]')!;
    expect(area.value).toBe("Be brief.");
    expect(card.textContent).toContain("9 / 16,384");
    act(() => setValue(area, ""));
    await act(async () => { button(card, "Save")!.click(); });
    await flush();
    expect(commands(sent, "update_bot").at(-1)).toEqual(expect.objectContaining({ botId: "scout", instructions: "" }));
    act(() => setValue(area, "x".repeat(16385)));
    expect(card.querySelector('[role="alert"]')?.textContent).toContain("16,384 characters");
    expect(button(card, "Save")!.disabled).toBe(true);
    act(() => setValue(area, "한".repeat(6000)));
    expect(card.querySelector('[role="alert"]')?.textContent).toContain("16,384 bytes");
    expect(button(card, "Save")!.disabled).toBe(true);
  });

  it("toggles excludeSharedMemory alone and links to Memory settings", async () => {
    const { host, sent, onOpenSettings } = await mountFake("scout");
    const card = cardOf(host, "Memory and isolation")!;
    const sw = card.querySelector<HTMLButtonElement>('[role="switch"]')!;
    expect(sw.getAttribute("aria-checked")).toBe("false");
    await act(async () => { sw.click(); });
    await flush();
    expect(commands(sent, "update_bot")).toEqual([{ type: "update_bot", reqId: expect.any(String), clientRequestId: expect.any(String), botId: "scout", excludeSharedMemory: true }]);
    act(() => button(card, "Open Memory settings")!.click());
    expect(onOpenSettings).toHaveBeenCalledWith("/settings/memory");
  });
});

describe("Settings > Bots hub and visibility", () => {
  it("links machines, channels and notifications without fake controls", async () => {
    const { host, onOpenSettings } = await mountFake("scout");
    const hub = cardOf(host, "Computers and channels")!;
    act(() => button(hub, "Manage machines")!.click());
    act(() => button(hub, "Manage channels")!.click());
    const vis = cardOf(host, "Visibility and notifications")!;
    act(() => button(vis, "Bot notifications")!.click());
    expect(onOpenSettings.mock.calls.map((c) => c[0])).toEqual(["/settings/machines", "/settings/channels", "/settings/notifications"]);
  });

  it("stores Show bot conversations in Threads on this device, off by default", async () => {
    const { host } = await mountFake("scout");
    const vis = cardOf(host, "Visibility and notifications")!;
    const sw = vis.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Show bot conversations in Threads"]')!;
    expect(sw.getAttribute("aria-checked")).toBe("false");
    expect(readShowBotConversationsInThreads()).toBe(false);
    act(() => sw.click());
    expect(sw.getAttribute("aria-checked")).toBe("true");
    expect(window.localStorage.getItem(SHOW_BOT_CONVERSATIONS_KEY)).toBe("1");
    expect(readShowBotConversationsInThreads()).toBe(true);
  });
});

describe("Settings > Bots lifecycle", () => {
  it("the main bot cannot be archived or deleted", async () => {
    const { host } = await mountFake("main");
    const life = cardOf(host, "Lifecycle")!;
    expect(life.textContent).toContain("can't be archived or deleted");
    expect(button(life, "Archive bot")).toBeNull();
    expect(button(life, "Delete permanently…")).toBeNull();
  });

  it("archives a member bot only after confirming", async () => {
    const { host, sent } = await mountFake("scout");
    const life = cardOf(host, "Lifecycle")!;
    act(() => button(life, "Archive bot")!.click());
    expect(commands(sent, "archive_bot")).toHaveLength(0);
    expect(life.textContent).toContain("conversation and notes are kept");
    await act(async () => { button(life, "Archive Scout")!.click(); });
    await flush();
    expect(commands(sent, "archive_bot")).toEqual([expect.objectContaining({ botId: "scout" })]);
  });

  it("Escape answers the archive question with Cancel", async () => {
    const { host, sent } = await mountFake("scout");
    const life = cardOf(host, "Lifecycle")!;
    act(() => button(life, "Archive bot")!.click());
    expect(life.querySelector("[data-archive-bot-dialog]")).not.toBeNull();
    act(() => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(life.querySelector("[data-archive-bot-dialog]")).toBeNull();
    expect(commands(sent, "archive_bot")).toHaveLength(0);
  });

  it("does not offer Archive while the host is away, also when the question was already open", async () => {
    const fake = new FakeHost(world(), { latency: 0, now: () => "2026-12-01T10:01:00.000Z" });
    const states = new Set<(state: ConnectionState) => void>();
    const onState = fake.onState.bind(fake);
    vi.spyOn(fake, "onState").mockImplementation((cb) => { states.add(cb); return onState(cb); });
    const { host } = mount(fake, { botId: "scout" });
    await flush();
    const life = cardOf(host, "Lifecycle")!;
    act(() => button(life, "Archive bot")!.click());
    expect(button(life, "Archive Scout")!.disabled).toBe(false);
    act(() => { for (const cb of states) cb("reconnecting" as ConnectionState); });
    await flush();
    expect(button(life, "Archive Scout")!.disabled).toBe(true);
    expect(button(life, "Cancel")!.disabled).toBe(false);
  });

  it("deletes only after typing the exact bot name, archiving an active bot first", async () => {
    const { host, sent, onSelectBot, onBotDeleted } = await mountFake("scout");
    const life = cardOf(host, "Lifecycle")!;
    act(() => button(life, "Delete permanently…")!.click());
    // The question is a dialog over the page: in sight wherever the card stands, with the keyboard in it.
    const dialog = document.querySelector<HTMLElement>("[data-delete-bot-dialog]")!;
    expect(host.contains(dialog)).toBe(false);
    expect(dialog.contains(document.activeElement)).toBe(true);
    const confirm = button(dialog, "Delete Scout")!;
    expect(confirm.disabled).toBe(true);
    expect(dialog.textContent).toContain("Scout's conversation");
    const typed = dialog.querySelector<HTMLInputElement>('input[aria-label="Type Scout to confirm"]')!;
    act(() => setValue(typed, "scout"));
    expect(button(dialog, "Delete Scout")!.disabled).toBe(true);
    act(() => setValue(typed, "Scout"));
    expect(button(dialog, "Delete Scout")!.disabled).toBe(false);
    await act(async () => { button(dialog, "Delete Scout")!.click(); });
    await flush();
    expect(sent.filter((f) => f.type === "archive_bot" || f.type === "delete_bot").map((f) => f.type)).toEqual(["archive_bot", "delete_bot"]);
    expect(onBotDeleted).toHaveBeenCalledWith("scout");
    expect(onSelectBot).not.toHaveBeenCalled();
  });

  it("an archived bot shows a restore banner, locks editing and offers Restore and Delete", async () => {
    const { host, sent } = await mountFake("old");
    const banner = host.querySelector<HTMLElement>("[data-archived-banner]")!;
    expect(banner.textContent).toContain("Old Helper is archived");
    expect(host.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.readOnly).toBe(true);
    expect(host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Instructions"]')!.readOnly).toBe(true);
    expect(cardOf(host, "Memory and isolation")!.querySelector<HTMLButtonElement>('[role="switch"]')!.disabled).toBe(true);
    const life = cardOf(host, "Lifecycle")!;
    expect(button(life, "Archive bot")).toBeNull();
    act(() => button(life, "Delete permanently…")!.click());
    const dialog = document.querySelector<HTMLElement>("[data-delete-bot-dialog]")!;
    act(() => setValue(dialog.querySelector<HTMLInputElement>('input[aria-label="Type Old Helper to confirm"]')!, "Old Helper"));
    await act(async () => { button(dialog, "Delete Old Helper")!.click(); });
    await flush();
    expect(commands(sent, "archive_bot")).toHaveLength(0);
    expect(commands(sent, "delete_bot")).toEqual([expect.objectContaining({ botId: "old" })]);
  });

  it("Escape answers the delete question with Cancel and goes back to the button", async () => {
    const { host, sent } = await mountFake("scout");
    const opener = button(cardOf(host, "Lifecycle")!, "Delete permanently…")!;
    opener.focus();
    act(() => opener.click());
    expect(document.querySelector("[data-delete-bot-dialog]")).not.toBeNull();
    act(() => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(document.querySelector("[data-delete-bot-dialog]")).toBeNull();
    expect(document.activeElement).toBe(opener);
    expect(sent.some((f) => f.type === "archive_bot" || f.type === "delete_bot")).toBe(false);
  });

  it("restores an archived bot", async () => {
    const { host, sent } = await mountFake("old");
    const banner = host.querySelector<HTMLElement>("[data-archived-banner]")!;
    await act(async () => { button(banner, "Restore bot")!.click(); });
    await flush();
    expect(commands(sent, "restore_bot")).toEqual([expect.objectContaining({ botId: "old" })]);
    expect(host.querySelector("[data-archived-banner]")).toBeNull();
  });
});

describe("Settings > Bots connection and saving states", () => {
  it("offline: shows a banner, disables saving and keeps drafts", async () => {
    const { host, fake } = await mountFake("scout");
    const identity = cardOf(host, "Identity")!;
    const name = identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
    act(() => setValue(name, "Scout draft"));
    await act(async () => { fake.drop(); });
    await flush(2);
    expect(host.querySelector("[data-offline-banner]")?.textContent).toMatch(/offline/i);
    expect(button(identity, "Save")!.disabled).toBe(true);
    expect(name.value).toBe("Scout draft");
    expect(cardOf(host, "Memory and isolation")!.querySelector<HTMLButtonElement>('[role="switch"]')!.disabled).toBe(true);
  });

  it("each card saves on its own and a refusal shows inline while keeping the input", async () => {
    const transport = new ManualTransport();
    const { host } = mount(transport, { botId: "scout" });
    const subId = transport.cardsSub();
    act(() => {
      transport.emit({ type: "bot_changed", subId, bot: MAIN });
      transport.emit({ type: "bot_changed", subId, bot: SCOUT });
      transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 1 } });
    });
    const identity = cardOf(host, "Identity")!;
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Two"));
    await act(async () => { button(identity, "Save")!.click(); });
    expect(identity.getAttribute("aria-busy")).toBe("true");
    const instructions = cardOf(host, "Instructions")!;
    expect(instructions.getAttribute("aria-busy")).not.toBe("true");
    act(() => setValue(instructions.querySelector<HTMLTextAreaElement>("textarea")!, "New rules"));
    expect(button(instructions, "Save")!.disabled).toBe(false);
    const update = transport.sent.find((f) => f.type === "update_bot");
    expect(update).toBeDefined();
    await act(async () => {
      transport.emit({ type: "command_result", reqId: (update as { reqId: string }).reqId, ok: false, error: { code: "invalid_request", message: "The host refused the name." } } as HostFrame);
    });
    expect(identity.getAttribute("aria-busy")).not.toBe("true");
    expect(identity.querySelector('[role="alert"]')?.textContent).toBe("The host refused the name.");
    expect(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("Scout Two");
  });

  it("uses neutral controls: no gradients and no one-sided accent borders", async () => {
    const { host } = await mountFake("scout");
    expect(host.innerHTML).not.toMatch(/gradient\(/);
    for (const el of host.querySelectorAll<HTMLElement>("*")) {
      const left = el.style.borderLeftWidth;
      if (left && left !== "unset") expect(left, el.outerHTML.slice(0, 80)).toBe(el.style.borderRightWidth);
    }
    // The only filled (ink) controls are primary actions; member colors appear only in faces and color swatches.
    for (const b of host.querySelectorAll<HTMLButtonElement>("button")) {
      const bg = b.style.backgroundColor;
      if (bg && bg !== "unset" && !b.dataset.color) expect(bg, b.textContent ?? "").toMatch(/^var\(--(raised-row-selected|goat2-(ink|selected-strong|surface-subtle|toggle-off))/);
    }
  });
});


describe("Settings > Bots review round 1: concurrent updates and pending saves", () => {
  function mountManual(botId: string) {
    const transport = new ManualTransport();
    const mounted = mount(transport, { botId });
    const subId = transport.cardsSub();
    act(() => {
      transport.emit({ type: "bot_changed", subId, bot: MAIN });
      transport.emit({ type: "bot_changed", subId, bot: SCOUT });
      transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 1 } });
    });
    const reply = async (type: string, bot: BotProfile, order: "bot-first" | "result-first" = "bot-first") => {
      const frame = [...transport.sent].reverse().find((f) => f.type === type) as { reqId: string } | undefined;
      expect(frame).toBeDefined();
      const changed = () => transport.emit({ type: "bot_changed", subId, bot });
      const result = () => transport.emit({ type: "command_result", reqId: frame!.reqId, ok: true, value: { botId: bot.botId, bot } } as HostFrame);
      if (order === "bot-first") { await act(async () => { changed(); }); await act(async () => { result(); }); }
      else { await act(async () => { result(); }); await act(async () => { changed(); }); }
    };
    const refuse = async (type: string, message: string) => {
      const frame = [...transport.sent].reverse().find((f) => f.type === type) as { reqId: string } | undefined;
      expect(frame).toBeDefined();
      await act(async () => {
        transport.emit({ type: "command_result", reqId: frame!.reqId, ok: false, error: { code: "invalid_request", message } } as HostFrame);
      });
    };
    return { ...mounted, transport, subId, reply, refuse };
  }

for (const order of ["bot-first", "result-first"] as const) {
    it("keeps instructions changed back to the old text while their save runs (" + order + ")", async () => {
      const { host, reply } = mountManual("scout");
      const card = cardOf(host, "Instructions")!;
      const area = card.querySelector<HTMLTextAreaElement>("textarea")!;
      act(() => setValue(area, "Rule B"));
      await act(async () => { button(card, "Save")!.click(); });
      act(() => setValue(area, "Be brief."));
      await reply("update_bot", { ...SCOUT, instructions: "Rule B" }, order);
      expect(area.value).toBe("Be brief.");
      expect(button(card, "Save")!.disabled).toBe(false);
      expect(host.querySelector('[data-bot-id="scout"]')?.textContent).toContain("Unsaved");
    });

    it("keeps a name changed back to the old name while its save runs (" + order + ")", async () => {
      const { host, reply } = mountManual("scout");
      const identity = cardOf(host, "Identity")!;
      const name = identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
      act(() => setValue(name, "Scout Prime"));
      await act(async () => { button(identity, "Save")!.click(); });
      act(() => setValue(name, "Scout"));
      await reply("update_bot", { ...SCOUT, name: "Scout Prime" }, order);
      expect(name.value).toBe("Scout");
      expect(button(identity, "Save")!.disabled).toBe(false);
    });
  }

  it("after a refused save, a change back to the host's text follows later host updates again", async () => {
    const { host, refuse, transport, subId } = mountManual("scout");
    const card = cardOf(host, "Instructions")!;
    const area = card.querySelector<HTMLTextAreaElement>("textarea")!;
    act(() => setValue(area, "Rule B"));
    await act(async () => { button(card, "Save")!.click(); });
    act(() => setValue(area, "Be brief."));
    await refuse("update_bot", "No.");
    expect(area.value).toBe("Be brief.");
    expect(button(card, "Save")!.disabled).toBe(true);
    act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, instructions: "Be kind." } }));
    expect(area.value).toBe("Be kind.");
  });

  it("a field changed and changed back follows the host again and is never sent", async () => {
    const { host, transport, subId } = mountManual("scout");
    const identity = cardOf(host, "Identity")!;
    const purpose = identity.querySelector<HTMLInputElement>('input[aria-label="Purpose"]')!;
    act(() => setValue(purpose, "Something else"));
    act(() => setValue(purpose, "Finds things"));
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Prime"));
    act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, purpose: "Changed elsewhere" } }));
    expect(purpose.value).toBe("Changed elsewhere");
    await act(async () => { button(identity, "Save")!.click(); });
    expect(transport.sent.filter((f) => f.type === "update_bot")).toEqual([
      { type: "update_bot", reqId: expect.any(String), clientRequestId: expect.any(String), botId: "scout", name: "Scout Prime" },
    ]);
  });

  it("instructions changed and changed back follow a later host update", async () => {
    const { host, transport, subId } = mountManual("scout");
    const card = cardOf(host, "Instructions")!;
    const area = card.querySelector<HTMLTextAreaElement>("textarea")!;
    act(() => setValue(area, "Be long."));
    act(() => setValue(area, "Be brief."));
    act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, instructions: "Be kind." } }));
    expect(area.value).toBe("Be kind.");
    expect(button(card, "Save")!.disabled).toBe(true);
    expect(host.querySelector('[data-bot-id="scout"]')?.textContent).not.toContain("Unsaved");
  });

  it("a save still running when switching bots stays busy and reports its refusal on return", async () => {
    const { host, rerender, refuse, transport } = mountManual("scout");
    act(() => setValue(cardOf(host, "Identity")!.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Two"));
    await act(async () => { button(cardOf(host, "Identity")!, "Save")!.click(); });
    rerender("main");
    rerender("scout");
    const identity = cardOf(host, "Identity")!;
    expect(identity.getAttribute("aria-busy")).toBe("true");
    expect(button(identity, "Saving…")!.disabled).toBe(true);
    rerender("main");
    await refuse("update_bot", "The host refused the name.");
    rerender("scout");
    const back = cardOf(host, "Identity")!;
    expect(back.getAttribute("aria-busy")).not.toBe("true");
    expect(back.querySelector('[role="alert"]')?.textContent).toBe("The host refused the name.");
    expect(back.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("Scout Two");
    expect(transport.sent.filter((f) => f.type === "update_bot")).toHaveLength(1);
  });

  it("saves only the fields the person touched, keeping a remote change to the others", async () => {
    const { host, transport, subId } = mountManual("scout");
    const identity = cardOf(host, "Identity")!;
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Prime"));
    act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, purpose: "Changed elsewhere", face: { shape: "round", color: "clay", goat: false } } }));
    expect(identity.querySelector<HTMLInputElement>('input[aria-label="Purpose"]')!.value).toBe("Changed elsewhere");
    await act(async () => { button(identity, "Save")!.click(); });
    const update = transport.sent.filter((f) => f.type === "update_bot");
    expect(update).toHaveLength(1);
    expect(update[0]).toEqual({ type: "update_bot", reqId: expect.any(String), clientRequestId: expect.any(String), botId: "scout", name: "Scout Prime" });
  });

  it("keeps instructions typed while a save is in flight", async () => {
    const { host, reply } = mountManual("scout");
    const card = cardOf(host, "Instructions")!;
    const area = card.querySelector<HTMLTextAreaElement>("textarea")!;
    act(() => setValue(area, "Rule A"));
    await act(async () => { button(card, "Save")!.click(); });
    act(() => setValue(area, "Rule A and B"));
    await reply("update_bot", { ...SCOUT, instructions: "Rule A" });
    expect(area.value).toBe("Rule A and B");
    expect(button(card, "Save")!.disabled).toBe(false);
  });

  it("keeps identity edits made while a save is in flight", async () => {
    const { host, reply } = mountManual("scout");
    const identity = cardOf(host, "Identity")!;
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout Prime"));
    await act(async () => { button(identity, "Save")!.click(); });
    act(() => setValue(identity.querySelector<HTMLInputElement>('input[aria-label="Purpose"]')!, "Finds more things"));
    await reply("update_bot", { ...SCOUT, name: "Scout Prime" });
    expect(identity.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("Scout Prime");
    expect(identity.querySelector<HTMLInputElement>('input[aria-label="Purpose"]')!.value).toBe("Finds more things");
    expect(button(identity, "Save")!.disabled).toBe(false);
  });

  it("keeps unsaved drafts when switching to another bot and back", async () => {
    const { host, rerender } = await mountFake("scout");
    act(() => setValue(cardOf(host, "Identity")!.querySelector<HTMLInputElement>('input[aria-label="Name"]')!, "Scout draft"));
    act(() => setValue(cardOf(host, "Instructions")!.querySelector<HTMLTextAreaElement>("textarea")!, "Draft rules"));
    rerender("main");
    expect(cardOf(host, "Identity")!.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("GOAT");
    expect(host.querySelector('[data-bot-id="scout"]')?.textContent).toContain("Unsaved");
    rerender("scout");
    expect(cardOf(host, "Identity")!.querySelector<HTMLInputElement>('input[aria-label="Name"]')!.value).toBe("Scout draft");
    expect(cardOf(host, "Instructions")!.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe("Draft rules");
  });

  it("keeps unsaved edits when the page is left, and names a newer version before replacing it", async () => {
    const { host, transport, subId, away, rerender } = mountManual("scout");
    const name = () => cardOf(host, "Identity")!.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
    const rules = () => cardOf(host, "Instructions")!.querySelector<HTMLTextAreaElement>("textarea")!;
    act(() => setValue(name(), "Scout draft"));
    act(() => setValue(rules(), "Draft rules"));
    away();
    expect(host.textContent).toBe("");
    rerender("scout");
    expect(name().value).toBe("Scout draft");
    expect(rules().value).toBe("Draft rules");
    expect(button(cardOf(host, "Instructions")!, "Save")).not.toBeNull();

    act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, instructions: "Written elsewhere" } }));
    const instructions = cardOf(host, "Instructions")!;
    expect(rules().value).toBe("Draft rules");
    expect(instructions.textContent).toContain("This changed while you were writing.");
    expect(button(instructions, "Replace with mine")).not.toBeNull();
    // The other card has nothing newer.
    expect(button(cardOf(host, "Identity")!, "Save")).not.toBeNull();
    act(() => button(instructions, "Use the new version")!.click());
    expect(rules().value).toBe("Written elsewhere");
    away();
    rerender("scout");
    expect(rules().value).toBe("Written elsewhere");
  });

  it("lets the Archived section collapse even while an archived bot is selected", async () => {
    const { host } = await mountFake("old");
    const picker = host.querySelector<HTMLElement>('nav[aria-label="Bots"]')!;
    const toggle = button(picker, "Archived (1)")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(picker.querySelector('[data-bot-id="old"]')).toBeNull();
  });
});


describe("fresh main bot model settings", () => {
  it("hides the host seed when onboarding skipped the model", async () => {
    vi.spyOn(welcomeSettings, "readWelcomeSettings").mockResolvedValue({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false } });
    const { host, sent } = await mountFake();
    const model = cardOf(host, "Model");
    expect(model?.textContent).toContain("Choose a model");
    expect(model?.textContent).not.toContain("gpt-6.1-sol");
    expect(commands(sent, "update_bot")).toHaveLength(0);
  });
});


describe("main bot settings read recovery", () => {
  it("retries a failed read on the same connection", async () => {
    vi.spyOn(welcomeSettings, "readWelcomeSettings")
      .mockResolvedValueOnce({ ok: false, error: "Read failed", unsupported: false })
      .mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false } });
    const { host, sent } = await mountFake();
    const model = cardOf(host, "Model")!;
    expect(model.textContent).toContain("Read failed");
    expect(model.textContent).not.toContain("gpt-6.1-sol");
    const retry = button(model, "Retry");
    expect(retry).not.toBeNull();
    await act(async () => { retry!.click(); await Promise.resolve(); });
    expect(model.textContent).toContain("Choose a model");
    expect(commands(sent, "update_bot")).toHaveLength(0);
  });
});
