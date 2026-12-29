// @vitest-environment jsdom
import { act } from "react";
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
const DEFAULT_MODEL = { instanceId: "codex", model: "gpt-6.1-sol" };
const card = (id: string, botId: string, title: string, archivedAt: string | null = null) => ({
  id, kind: "bot", title, projectId: null, botId, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: DEFAULT_MODEL, runtimeMode: "full-access", cwd: "~" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
  followUpMode: "followup", archivedAt, updatedAt: "2026-12-01T10:00:00.000Z", epoch: "e1", appliedSeq: 0, cardSeq: 1,
}) as ThreadCard;

const makeBot = (botId: string, name: string, purpose: string, color: string, extra: Partial<BotProfile> = {}): BotProfile => ({
  botId, name, purpose, face: { shape: "round", color, goat: false }, role: "member",
  sessionThreadId: `t-${botId}`, defaultModelSelection: DEFAULT_MODEL, ...extra,
});
const MAIN = makeBot("main", "GOAT", "Chief of staff", "goat", { face: { shape: "squircle", color: "goat", goat: true }, role: "main" });
const SCOUT = makeBot("scout", "Scout", "Finds things", "slate", { instructions: "Be brief." });
const OLD = makeBot("old", "Old Helper", "Retired", "clay", { archivedAt: "2026-11-30T10:00:00.000Z" });

const world = (): FakeWorld => ({
  epoch: "e1",
  bots: [{ ...SCOUT }, { ...MAIN }, { ...OLD }],
  threads: {
    "t-main": { card: card("t-main", "main", "GOAT"), lines: [] },
    "t-scout": { card: card("t-scout", "scout", "Scout"), lines: [] },
    "t-old": { card: card("t-old", "old", "Old Helper", OLD.archivedAt ?? null), lines: [] },
  },
});

const makePort = (entries: ReadonlyArray<ServerProviderEntry>) => ({
  subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
  onRefused: () => () => {},
  watchState: () => () => {},
  call: vi.fn().mockResolvedValue(undefined),
}) as unknown as HostProviderPort;

async function flush(times = 6) {
  await act(async () => {
    for (let i = 0; i < times; i++) await new Promise((r) => setTimeout(r, 0));
  });
}

function mount(transport: Transport, props: Partial<Parameters<typeof BotSettingsMain>[0]> = {}) {
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const onSelectBot = vi.fn(), onOpenSettings = vi.fn(), onBotDeleted = vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const rerender = (botId: string | null) => act(() => root.render(
    <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }}>
      <ProvidersProvider port={makePort(demoProviderEntries("2026-12-01T10:00:00.000Z"))}>
        <BotSettingsMain onSelectBot={onSelectBot} onOpenSettings={onOpenSettings} onBotDeleted={onBotDeleted} {...props} botId={botId} />
      </ProvidersProvider>
    </HostProvider>,
  ));
  rerender(props.botId ?? null);
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return { host, client, onSelectBot, onOpenSettings, onBotDeleted, rerender, away: () => act(() => root.render(null)) };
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
const clickBtn = (root: ParentNode, name: string) => act(async () => { button(root, name)!.click(); });
const cardOf = (host: HTMLElement, name: string) => host.querySelector<HTMLElement>(`section[aria-label="${name}"]`)!;
const nameInput = (root: ParentNode) => root.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
const purposeInput = (root: ParentNode) => root.querySelector<HTMLInputElement>('input[aria-label="Purpose"]')!;
const rulesInput = (root: ParentNode) => root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Instructions"]')!;
const pressEsc = () => act(() => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
const saveCard = async (host: HTMLElement, section: string, doFlush = false) => { await clickBtn(cardOf(host, section), "Save"); if (doFlush) await flush(); };
const openDeleteDialog = (host: HTMLElement) => {
  act(() => button(cardOf(host, "Lifecycle"), "Delete permanently…")!.click());
  return document.querySelector<HTMLElement>("[data-delete-bot-dialog]")!;
};
const expectExactUpdate = (sent: ClientFrame[], fields: Record<string, unknown>) =>
  expect(commands(sent, "update_bot")).toEqual([{ type: "update_bot", reqId: expect.any(String), clientRequestId: expect.any(String), ...fields }]);

function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
  act(() => {
    Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

class ManualTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
  cardsSub(): string { const f = this.sent.find((x) => x.type === "subscribe_cards"); return f && f.type === "subscribe_cards" ? f.subId : ""; }
}

function mountManual(botId: string, bots: BotProfile[] = [MAIN, SCOUT]) {
  const transport = new ManualTransport();
  const mounted = mount(transport, { botId });
  const subId = transport.cardsSub();
  act(() => {
    for (const bot of bots) transport.emit({ type: "bot_changed", subId, bot });
    transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 1 } });
  });
  const lastReqId = (typeName: string) => {
    const frame = [...transport.sent].reverse().find((f) => f.type === typeName) as { reqId: string } | undefined;
    expect(frame).toBeDefined();
    return frame!.reqId;
  };
  const emitScout = (patch: Partial<BotProfile>) => act(() => transport.emit({ type: "bot_changed", subId, bot: { ...SCOUT, ...patch } }));
  const reply = async (typeName: string, bot: BotProfile, order: "bot-first" | "result-first" = "bot-first") => {
    const reqId = lastReqId(typeName);
    const changed = () => transport.emit({ type: "bot_changed", subId, bot });
    const result = () => transport.emit({ type: "command_result", reqId, ok: true, value: { botId: bot.botId, bot } } as HostFrame);
    const steps = order === "bot-first" ? [changed, result] : [result, changed];
    for (const step of steps) await act(async () => { step(); });
  };
  const refuse = async (typeName: string, message: string) => {
    const reqId = lastReqId(typeName);
    await act(async () => { transport.emit({ type: "command_result", reqId, ok: false, error: { code: "invalid_request", message } } as HostFrame); });
  };
  return { ...mounted, transport, subId, emitScout, reply, refuse };
}

beforeEach(() => {
  document.body.innerHTML = "";
  window.localStorage.clear();
  HTMLElement.prototype.scrollIntoView = vi.fn();
  vi.stubGlobal("requestAnimationFrame", ((cb: FrameRequestCallback) => { cb(0); return 1; }) as typeof requestAnimationFrame);
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("matchMedia", vi.fn((media: string) => ({
    matches: false, media, onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(() => false),
  })));
  if (typeof globalThis.ResizeObserver === "undefined") {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Settings > Bots picker", () => {
  it("lists the main bot first with a Main badge, then active members, and folds archived bots", async () => {
    const { host, onSelectBot } = await mountFake();
    expect(host.querySelector("h1")?.textContent).toBe("Bots");
    expect(button(host, "New bot")).not.toBeNull();
    const picker = host.querySelector<HTMLElement>('nav[aria-label="Bots"]')!;
    expect([...picker.querySelectorAll<HTMLButtonElement>("button[data-bot-id]")].map((b) => b.dataset.botId)).toEqual(["main", "scout"]);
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
    act(() => setWebLocaleForTest("ko"));
    const { host } = await mountFake();
    expect(host.querySelector("h1")?.textContent).toBe("봇");
    expect(button(host, "새 봇")).not.toBeNull();
    const picker = host.querySelector<HTMLElement>('nav[aria-label="봇"]')!;
    expect(picker.querySelector('[data-bot-id="main"] [data-main-badge]')?.textContent).toBe("메인");
    expect(button(picker, "보관됨 (1)")).not.toBeNull();
    expect(cardOf(host, "지침")).not.toBeNull();
    expect(cardOf(host, "수명 주기").textContent).toContain("메인 봇이라 보관하거나 삭제할 수 없어요.");
    act(() => setWebLocaleForTest("en"));
    expect(host.querySelector("h1")?.textContent).toBe("Bots");
    expect(button(picker, "Archived (1)")).not.toBeNull();
  });

  it("falls back to the main bot when the botId is unknown or gone", async () => {
    const { host } = await mountFake("deleted-bot");
    expect(nameInput(host).value).toBe("GOAT");
    expect(host.querySelector('[data-bot-id="main"]')?.getAttribute("aria-current")).toBe("true");
  });

  it("shows a skeleton while bots load, never an empty list", () => {
    const { host } = mount(new ManualTransport());
    expect(host.querySelector('[aria-busy="true"]')).not.toBeNull();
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
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    await act(async () => { toggle.click(); });
    await flush();
    expect(commands(sent, "update_bot")).toContainEqual(expect.objectContaining({ type: "update_bot", botId: "scout", finalConfirm: true }));
  });

  it("saves only changed identity fields with update_bot and keeps member faces goat:false", async () => {
    const { host, sent } = await mountFake("scout");
    const identity = cardOf(host, "Identity");
    expect(button(identity, "Save")!.disabled).toBe(true);
    expect(button(identity, "Discard")!.disabled).toBe(true);
    type(nameInput(identity), "Scout Prime");
    act(() => button(identity, "Color Clay")!.click());
    expect(button(identity, "Save")!.disabled).toBe(false);
    await saveCard(host, "Identity", true);
    expect(commands(sent, "update_bot")).toEqual([
      expect.objectContaining({ type: "update_bot", botId: "scout", name: "Scout Prime", face: { shape: "round", color: "clay", goat: false } }),
    ]);
    expect(commands(sent, "update_bot")[0]).not.toHaveProperty("purpose");
    expect(nameInput(identity).value).toBe("Scout Prime");
    expect(button(identity, "Save")!.disabled).toBe(true);
  });

  it("refuses an empty name and discards drafts", async () => {
    const { host, sent } = await mountFake("scout");
    const identity = cardOf(host, "Identity");
    type(nameInput(identity), "   ");
    expect(button(identity, "Save")!.disabled).toBe(true);
    expect(identity.querySelector('[role="alert"]')?.textContent).toBe("Give the bot a name.");
    act(() => button(identity, "Discard")!.click());
    expect(nameInput(identity).value).toBe("Scout");
    expect(commands(sent, "update_bot")).toHaveLength(0);
  });

  it("allows editing the main bot's face with animated presets, AI generation, and upload", async () => {
    const { host, sent } = await mountFake("main");
    const identity = cardOf(host, "Identity");
    for (const sel of ['button[data-shape="goat"]', 'button[data-shape="cat"]', 'button[data-face-tab="generate"]', 'button[data-face-tab="upload"]']) {
      expect(identity.querySelector(sel)).not.toBeNull();
    }
    act(() => identity.querySelector<HTMLButtonElement>('button[data-shape="cat"]')!.click());
    await saveCard(host, "Identity", true);
    expect(commands(sent, "update_bot")).toEqual([expect.objectContaining({ botId: "main", face: expect.objectContaining({ shape: "cat" }) })]);
  });

  it("highlights the active color swatch and renders the hex fill when a bot stores its face color as hex", () => {
    const { host } = mountManual("scout", [MAIN, { ...SCOUT, face: { shape: "round", color: "#d6a23f", goat: false } }]);
    const identity = cardOf(host, "Identity");
    expect(identity.querySelector('button[data-color="wheat"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(identity.querySelector('button[data-color="zinc"]')?.getAttribute("aria-pressed")).toBe("false");
    expect(identity.querySelector('[data-part="body"]')?.getAttribute("fill")).toBe("#D6A23F");
  });

  it("saves instructions, clears them with an empty string and guards the 16,384 limits", async () => {
    const { host, sent } = await mountFake("scout");
    const section = cardOf(host, "Instructions");
    const area = rulesInput(section);
    expect(area.value).toBe("Be brief.");
    expect(section.textContent).toContain("9 / 16,384");
    type(area, "");
    await saveCard(host, "Instructions", true);
    expect(commands(sent, "update_bot").at(-1)).toEqual(expect.objectContaining({ botId: "scout", instructions: "" }));
    for (const [text, msg] of [["x".repeat(16385), "16,384 characters"], ["한".repeat(6000), "16,384 bytes"]] as const) {
      type(area, text);
      expect(section.querySelector('[role="alert"]')?.textContent).toContain(msg);
      expect(button(section, "Save")!.disabled).toBe(true);
    }
  });

  it("toggles excludeSharedMemory alone and links to Memory settings", async () => {
    const { host, sent, onOpenSettings } = await mountFake("scout");
    const section = cardOf(host, "Memory and isolation");
    const sw = section.querySelector<HTMLButtonElement>('[role="switch"]')!;
    expect(sw.getAttribute("aria-checked")).toBe("false");
    await act(async () => { sw.click(); });
    await flush();
    expectExactUpdate(sent, { botId: "scout", excludeSharedMemory: true });
    act(() => button(section, "Open Memory settings")!.click());
    expect(onOpenSettings).toHaveBeenCalledWith("/settings/memory");
  });
});

describe("Settings > Bots hub and visibility", () => {
  it("links machines, channels and notifications without fake controls", async () => {
    const { host, onOpenSettings } = await mountFake("scout");
    const hub = cardOf(host, "Computers and channels");
    act(() => button(hub, "Manage machines")!.click());
    act(() => button(hub, "Manage channels")!.click());
    act(() => button(cardOf(host, "Visibility and notifications"), "Bot notifications")!.click());
    expect(onOpenSettings.mock.calls.map((c) => c[0])).toEqual(["/settings/machines", "/settings/channels", "/settings/notifications"]);
  });

  it("stores Show bot conversations in Threads on this device, off by default", async () => {
    const { host } = await mountFake("scout");
    const sw = cardOf(host, "Visibility and notifications").querySelector<HTMLButtonElement>('[role="switch"][aria-label="Show bot conversations in Threads"]')!;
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
    const life = cardOf(host, "Lifecycle");
    expect(life.textContent).toContain("can't be archived or deleted");
    expect(button(life, "Archive bot")).toBeNull();
    expect(button(life, "Delete permanently…")).toBeNull();
  });

  it("archives a member bot only after confirming and cancels on Escape", async () => {
    const { host, sent } = await mountFake("scout");
    const life = cardOf(host, "Lifecycle");
    act(() => button(life, "Archive bot")!.click());
    expect(life.querySelector("[data-archive-bot-dialog]")).not.toBeNull();
    pressEsc();
    expect(life.querySelector("[data-archive-bot-dialog]")).toBeNull();
    expect(commands(sent, "archive_bot")).toHaveLength(0);

    act(() => button(life, "Archive bot")!.click());
    expect(commands(sent, "archive_bot")).toHaveLength(0);
    expect(life.textContent).toContain("conversation and notes are kept");
    await clickBtn(life, "Archive Scout");
    await flush();
    expect(commands(sent, "archive_bot")).toEqual([expect.objectContaining({ botId: "scout" })]);
  });

  it("does not offer Archive while the host is away, also when the question was already open", async () => {
    const fake = new FakeHost(world(), { latency: 0, now: () => "2026-12-01T10:01:00.000Z" });
    const states = new Set<(state: ConnectionState) => void>();
    const onState = fake.onState.bind(fake);
    vi.spyOn(fake, "onState").mockImplementation((cb) => { states.add(cb); return onState(cb); });
    const { host } = mount(fake, { botId: "scout" });
    await flush();
    const life = cardOf(host, "Lifecycle");
    act(() => button(life, "Archive bot")!.click());
    expect(button(life, "Archive Scout")!.disabled).toBe(false);
    act(() => { for (const cb of states) cb("reconnecting" as ConnectionState); });
    await flush();
    expect(button(life, "Archive Scout")!.disabled).toBe(true);
    expect(button(life, "Cancel")!.disabled).toBe(false);
  });

  it("deletes only after typing the exact bot name (archiving active first) and cancels on Escape restoring focus", async () => {
    const { host, sent, onSelectBot, onBotDeleted } = await mountFake("scout");
    const opener = button(cardOf(host, "Lifecycle"), "Delete permanently…")!;
    opener.focus();
    const firstDialog = openDeleteDialog(host);
    expect(host.contains(firstDialog)).toBe(false);
    expect(firstDialog.contains(document.activeElement)).toBe(true);
    pressEsc();
    expect(document.querySelector("[data-delete-bot-dialog]")).toBeNull();
    expect(document.activeElement).toBe(opener);
    expect(sent.some((f) => f.type === "archive_bot" || f.type === "delete_bot")).toBe(false);

    const dialog = openDeleteDialog(host);
    expect(button(dialog, "Delete Scout")!.disabled).toBe(true);
    expect(dialog.textContent).toContain("Scout's conversation");
    const typed = dialog.querySelector<HTMLInputElement>('input[aria-label="Type Scout to confirm"]')!;
    type(typed, "scout");
    expect(button(dialog, "Delete Scout")!.disabled).toBe(true);
    type(typed, "Scout");
    expect(button(dialog, "Delete Scout")!.disabled).toBe(false);
    await clickBtn(dialog, "Delete Scout");
    await flush();
    expect(sent.filter((f) => f.type === "archive_bot" || f.type === "delete_bot").map((f) => f.type)).toEqual(["archive_bot", "delete_bot"]);
    expect(onBotDeleted).toHaveBeenCalledWith("scout");
    expect(onSelectBot).not.toHaveBeenCalled();
  });

  it("an archived bot shows a restore banner, locks editing, and offers Restore and Delete", async () => {
    const { host, sent } = await mountFake("old");
    expect(host.querySelector("[data-archived-banner]")?.textContent).toContain("Old Helper is archived");
    expect(nameInput(host).readOnly).toBe(true);
    expect(rulesInput(host).readOnly).toBe(true);
    expect(cardOf(host, "Memory and isolation").querySelector<HTMLButtonElement>('[role="switch"]')!.disabled).toBe(true);
    expect(button(cardOf(host, "Lifecycle"), "Archive bot")).toBeNull();
    const dialog = openDeleteDialog(host);
    type(dialog.querySelector<HTMLInputElement>('input[aria-label="Type Old Helper to confirm"]')!, "Old Helper");
    await clickBtn(dialog, "Delete Old Helper");
    await flush();
    expect(commands(sent, "archive_bot")).toHaveLength(0);
    expect(commands(sent, "delete_bot")).toEqual([expect.objectContaining({ botId: "old" })]);
  });

  it("restores an archived bot", async () => {
    const { host, sent } = await mountFake("old");
    await clickBtn(host.querySelector<HTMLElement>("[data-archived-banner]")!, "Restore bot");
    await flush();
    expect(commands(sent, "restore_bot")).toEqual([expect.objectContaining({ botId: "old" })]);
    expect(host.querySelector("[data-archived-banner]")).toBeNull();
  });
});

describe("Settings > Bots connection and saving states", () => {
  it("offline: shows a banner, disables saving and keeps drafts", async () => {
    const { host, fake } = await mountFake("scout");
    const identity = cardOf(host, "Identity");
    type(nameInput(identity), "Scout draft");
    await act(async () => { fake.drop(); });
    await flush(2);
    expect(host.querySelector("[data-offline-banner]")?.textContent).toMatch(/offline/i);
    expect(button(identity, "Save")!.disabled).toBe(true);
    expect(nameInput(identity).value).toBe("Scout draft");
    expect(cardOf(host, "Memory and isolation").querySelector<HTMLButtonElement>('[role="switch"]')!.disabled).toBe(true);
  });

  it("each card saves on its own and a refusal shows inline while keeping the input", async () => {
    const { host, refuse } = mountManual("scout");
    const identity = cardOf(host, "Identity");
    type(nameInput(identity), "Scout Two");
    await saveCard(host, "Identity");
    expect(identity.getAttribute("aria-busy")).toBe("true");
    const instructions = cardOf(host, "Instructions");
    expect(instructions.getAttribute("aria-busy")).not.toBe("true");
    type(rulesInput(instructions), "New rules");
    expect(button(instructions, "Save")!.disabled).toBe(false);
    await refuse("update_bot", "The host refused the name.");
    expect(identity.getAttribute("aria-busy")).not.toBe("true");
    expect(identity.querySelector('[role="alert"]')?.textContent).toBe("The host refused the name.");
    expect(nameInput(identity).value).toBe("Scout Two");
  });
});

describe("Settings > Bots concurrent updates and pending saves", () => {
  it.each([
    ["instructions", "Instructions", "Rule B", "Be brief.", "bot-first"],
    ["instructions", "Instructions", "Rule B", "Be brief.", "result-first"],
    ["name", "Identity", "Scout Prime", "Scout", "bot-first"],
    ["name", "Identity", "Scout Prime", "Scout", "result-first"],
  ] as const)("keeps %s changed back to old value while its save runs (%s: %s -> %s, %s)", async (field, sectionName, nextVal, oldVal, order) => {
    const { host, reply } = mountManual("scout");
    const section = cardOf(host, sectionName);
    const input = field === "instructions" ? rulesInput(section) : nameInput(section);
    type(input, nextVal);
    await saveCard(host, sectionName);
    type(input, oldVal);
    await reply("update_bot", { ...SCOUT, [field]: nextVal }, order);
    expect(input.value).toBe(oldVal);
    expect(button(section, "Save")!.disabled).toBe(false);
    if (field === "instructions") expect(host.querySelector('[data-bot-id="scout"]')?.textContent).toContain("Unsaved");
  });

  it("after a refused save, a change back to the host's text follows later host updates again", async () => {
    const { host, refuse, emitScout } = mountManual("scout");
    const section = cardOf(host, "Instructions");
    const area = rulesInput(section);
    type(area, "Rule B");
    await saveCard(host, "Instructions");
    type(area, "Be brief.");
    await refuse("update_bot", "No.");
    expect(area.value).toBe("Be brief.");
    expect(button(section, "Save")!.disabled).toBe(true);
    emitScout({ instructions: "Be kind." });
    expect(area.value).toBe("Be kind.");
  });

  it("reverted identity fields and instructions follow later host updates and are never sent", async () => {
    const { host, transport, emitScout } = mountManual("scout");
    const identity = cardOf(host, "Identity");
    const instructions = cardOf(host, "Instructions");
    type(rulesInput(instructions), "Be long.");
    type(rulesInput(instructions), "Be brief.");
    emitScout({ instructions: "Be kind." });
    expect(rulesInput(instructions).value).toBe("Be kind.");
    expect(button(instructions, "Save")!.disabled).toBe(true);
    expect(host.querySelector('[data-bot-id="scout"]')?.textContent).not.toContain("Unsaved");

    type(purposeInput(identity), "Something else");
    type(purposeInput(identity), "Finds things");
    type(nameInput(identity), "Scout Prime");
    emitScout({ instructions: "Be kind.", purpose: "Changed elsewhere" });
    expect(purposeInput(identity).value).toBe("Changed elsewhere");
    await saveCard(host, "Identity");
    expectExactUpdate(transport.sent, { botId: "scout", name: "Scout Prime" });
  });

  it("a save still running when switching bots stays busy and reports its refusal on return", async () => {
    const { host, rerender, refuse, transport } = mountManual("scout");
    type(nameInput(cardOf(host, "Identity")), "Scout Two");
    await saveCard(host, "Identity");
    rerender("main");
    rerender("scout");
    expect(cardOf(host, "Identity").getAttribute("aria-busy")).toBe("true");
    expect(button(cardOf(host, "Identity"), "Saving…")!.disabled).toBe(true);
    rerender("main");
    await refuse("update_bot", "The host refused the name.");
    rerender("scout");
    const back = cardOf(host, "Identity");
    expect(back.getAttribute("aria-busy")).not.toBe("true");
    expect(back.querySelector('[role="alert"]')?.textContent).toBe("The host refused the name.");
    expect(nameInput(back).value).toBe("Scout Two");
    expect(commands(transport.sent, "update_bot")).toHaveLength(1);
  });

  it("saves only touched fields while keeping remote updates and edits typed in flight", async () => {
    const { host, transport, emitScout, reply } = mountManual("scout");
    const identity = cardOf(host, "Identity");
    type(nameInput(identity), "Scout Prime");
    emitScout({ purpose: "Changed elsewhere", face: { shape: "round", color: "clay", goat: false } });
    expect(purposeInput(identity).value).toBe("Changed elsewhere");
    await saveCard(host, "Identity");
    expectExactUpdate(transport.sent, { botId: "scout", name: "Scout Prime" });
    type(purposeInput(identity), "Finds more things");
    await reply("update_bot", { ...SCOUT, name: "Scout Prime", purpose: "Changed elsewhere", face: { shape: "round", color: "clay", goat: false } });
    expect(nameInput(identity).value).toBe("Scout Prime");
    expect(purposeInput(identity).value).toBe("Finds more things");
    expect(button(identity, "Save")!.disabled).toBe(false);

    const instructions = cardOf(host, "Instructions");
    type(rulesInput(instructions), "Rule A");
    await saveCard(host, "Instructions");
    type(rulesInput(instructions), "Rule A and B");
    await reply("update_bot", { ...SCOUT, name: "Scout Prime", instructions: "Rule A" });
    expect(rulesInput(instructions).value).toBe("Rule A and B");
    expect(button(instructions, "Save")!.disabled).toBe(false);
  });

  it("keeps unsaved drafts when switching to another bot and back", async () => {
    const { host, rerender } = await mountFake("scout");
    type(nameInput(cardOf(host, "Identity")), "Scout draft");
    type(rulesInput(cardOf(host, "Instructions")), "Draft rules");
    rerender("main");
    expect(nameInput(cardOf(host, "Identity")).value).toBe("GOAT");
    expect(host.querySelector('[data-bot-id="scout"]')?.textContent).toContain("Unsaved");
    rerender("scout");
    expect(nameInput(cardOf(host, "Identity")).value).toBe("Scout draft");
    expect(rulesInput(cardOf(host, "Instructions")).value).toBe("Draft rules");
  });

  it("keeps unsaved edits when the page is left, and names a newer version before replacing it", async () => {
    const { host, emitScout, away, rerender } = mountManual("scout");
    type(nameInput(cardOf(host, "Identity")), "Scout draft");
    type(rulesInput(cardOf(host, "Instructions")), "Draft rules");
    away();
    expect(host.textContent).toBe("");
    rerender("scout");
    expect(nameInput(cardOf(host, "Identity")).value).toBe("Scout draft");
    expect(rulesInput(cardOf(host, "Instructions")).value).toBe("Draft rules");
    expect(button(cardOf(host, "Instructions"), "Save")).not.toBeNull();

    emitScout({ instructions: "Written elsewhere" });
    const instructions = cardOf(host, "Instructions");
    expect(rulesInput(instructions).value).toBe("Draft rules");
    expect(instructions.textContent).toContain("This changed while you were writing.");
    expect(button(instructions, "Replace with mine")).not.toBeNull();
    expect(button(cardOf(host, "Identity"), "Save")).not.toBeNull();
    act(() => button(instructions, "Use the new version")!.click());
    expect(rulesInput(instructions).value).toBe("Written elsewhere");
    away();
    rerender("scout");
    expect(rulesInput(cardOf(host, "Instructions")).value).toBe("Written elsewhere");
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

describe("Settings > Bots main bot model settings", () => {
  it("hides the host seed when onboarding skipped the model and retries a failed read", async () => {
    vi.spyOn(welcomeSettings, "readWelcomeSettings")
      .mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false } })
      .mockResolvedValueOnce({ ok: false, error: "Read failed", unsupported: false })
      .mockResolvedValueOnce({ ok: true, value: { onboardingCompletedAt: "2026-12-05", mainBotModelChosenByPerson: false } });

    const first = await mountFake();
    expect(cardOf(first.host, "Model").textContent).toContain("Choose a model");
    expect(cardOf(first.host, "Model").textContent).not.toContain("gpt-6.1-sol");
    expect(commands(first.sent, "update_bot")).toHaveLength(0);
    cleanup?.();
    cleanup = null;

    const { host, sent } = await mountFake();
    const model = cardOf(host, "Model");
    expect(model.textContent).toContain("Read failed");
    expect(model.textContent).not.toContain("gpt-6.1-sol");
    const retry = button(model, "Retry");
    expect(retry).not.toBeNull();
    await act(async () => { retry!.click(); await Promise.resolve(); });
    expect(model.textContent).toContain("Choose a model");
    expect(commands(sent, "update_bot")).toHaveLength(0);
  });
});
