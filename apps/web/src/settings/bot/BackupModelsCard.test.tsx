// @vitest-environment jsdom
// S5c-C2 (PRD v3 §2.4 B1, bot-settings-spec §3.2 #2): Settings > Bots > Backup models. Default "Ask before switching"
// (no approvedFallbacks), at most four, another provider only after an explicit agreement recorded as consent, and nothing
// about backups sent to a host without host_status.botModelPolicy. Red-first: written before the card was mounted.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotProfile, ServerProviderEntry } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { BotSettingsMain } from "../../providers/BotSettings.tsx";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import { BotChatTestTransport, installTimelineDomShims } from "../../bot-home/botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const SCOUT: BotProfile = { botId: "scout", name: "Scout", purpose: "Finds things", face: { shape: "round", color: "slate", goat: false }, role: "member", sessionThreadId: "t-scout", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } };

const port = (entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort => ({
  subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
  onRefused: () => () => {},
  watchState: () => () => {},
  call: vi.fn().mockResolvedValue(undefined),
}) as unknown as HostProviderPort;

let cleanup: (() => void) | null = null;
let restore: (() => void) | null = null;
beforeEach(() => { restore = installTimelineDomShims(); HTMLElement.prototype.scrollIntoView = vi.fn(); });
afterEach(() => { cleanup?.(); cleanup = null; restore?.(); restore = null; });

async function flush() {
  await act(async () => { for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0)); });
}

async function mount(status: Record<string, unknown>, bot: BotProfile = SCOUT) {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cards = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
  transport.emit({ type: "bot_changed", subId: cards.subId, bot } as HostFrame);
  transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 1 } } as HostFrame);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ProvidersProvider port={port(demoProviderEntries("2026-12-01T10:00:00.000Z"))}>
        <BotSettingsMain botId="scout" onSelectBot={vi.fn()} onOpenSettings={vi.fn()} onBotDeleted={vi.fn()} />
      </ProvidersProvider>
    </HostProvider>,
  ));
  act(() => {
    for (const sub of transport.sent.filter((f) => f.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") transport.emit({ type: "host_status", subId: sub.subId, pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 }, ...status } as unknown as HostFrame);
    }
  });
  await flush();
  cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };
  return { transport, host };
}

const card = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-bot-card="backup-models"]');
const button = (scope: HTMLElement | null, label: string) =>
  [...(scope?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent === label || b.getAttribute("aria-label") === label);
const updates = (transport: BotChatTestTransport) => transport.sent.filter((f) => f.type === "update_bot");

function pick(host: HTMLElement, value: string) {
  const select = card(host)?.querySelector<HTMLSelectElement>('select[aria-label="Add a backup model"]');
  if (!select) throw new Error("no backup model picker");
  act(() => {
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

describe("Settings > Bots > Backup models (S5c-C2)", () => {
  it("without host_status.botModelPolicy: Ask before switching, no picker, and nothing about backups is sent", async () => {
    const { transport, host } = await mount({});
    const c = card(host);
    expect(c).not.toBeNull();
    expect(c?.querySelector('[data-backup-posture="ask"]')?.textContent).toContain("Ask before switching");
    expect(c?.textContent).toContain("This host can't keep backup models");
    expect(c?.querySelector("select")).toBeNull();
    expect(updates(transport).some((f) => "approvedFallbacks" in f)).toBe(false);
  });

  it("defaults to Ask before switching and saves a same-provider backup with update_bot approvedFallbacks, no consent", async () => {
    const { transport, host } = await mount({ botModelPolicy: true });
    expect(card(host)?.querySelector('[data-backup-posture="ask"]')).not.toBeNull();
    pick(host, "codex::gpt-6.1-terra");
    act(() => button(card(host), "Add")?.click());
    expect(card(host)?.querySelector("[data-backup-consent]")).toBeNull();
    expect(card(host)?.querySelector('[data-backup-model="codex::gpt-6.1-terra"]')).not.toBeNull();
    act(() => button(card(host), "Save")?.click());
    expect(updates(transport).at(-1)).toMatchObject({ type: "update_bot", botId: "scout", approvedFallbacks: [{ selection: { instanceId: "codex", model: "gpt-6.1-terra" } }] });
    expect((updates(transport).at(-1) as unknown as { approvedFallbacks: Array<Record<string, unknown>> }).approvedFallbacks[0]).not.toHaveProperty("consent");
  });

  it("another provider needs an explicit agreement, recorded as bot_fallback consent from the bot's provider", async () => {
    const { transport, host } = await mount({ botModelPolicy: true });
    pick(host, "claudeAgent::claude-opus-5-5");
    act(() => button(card(host), "Add")?.click());
    const consent = card(host)?.querySelector<HTMLElement>("[data-backup-consent]");
    expect(consent).not.toBeNull();
    expect(consent?.textContent).toContain("data terms");
    expect(consent?.querySelector("[data-backup-consent-note]")?.textContent).toContain("doesn't run a reply on another provider yet");
    act(() => button(consent ?? null, "Cancel")?.click());
    expect(card(host)?.querySelector("[data-backup-list]")).toBeNull();
    pick(host, "claudeAgent::claude-opus-5-5");
    act(() => button(card(host), "Add")?.click());
    const allow = [...(card(host)?.querySelectorAll<HTMLButtonElement>("[data-backup-consent] button") ?? [])].find((b) => b.textContent?.startsWith("Allow "));
    act(() => allow?.click());
    act(() => button(card(host), "Save")?.click());
    const sent = updates(transport).at(-1) as unknown as { approvedFallbacks: Array<{ selection: unknown; consent: { fromProvider: string; selection: unknown; consentedAt: string; scope: string } }> };
    expect(sent.approvedFallbacks).toHaveLength(1);
    expect(sent.approvedFallbacks[0]?.selection).toEqual({ instanceId: "claudeAgent", model: "claude-opus-5-5" });
    expect(sent.approvedFallbacks[0]?.consent).toMatchObject({ fromProvider: "codex", selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" }, scope: "bot_fallback" });
    expect(Number.isNaN(Date.parse(sent.approvedFallbacks[0]?.consent.consentedAt ?? ""))).toBe(false);
  });

  it("stops at four backups", async () => {
    const { host } = await mount({ botModelPolicy: true });
    const codex = [...(card(host)?.querySelectorAll<HTMLOptionElement>("select option") ?? [])].filter((o) => o.value.startsWith("codex::")).map((o) => o.value);
    expect(codex.length).toBeGreaterThanOrEqual(3);
    for (const value of codex.slice(0, 3)) {
      pick(host, value);
      act(() => button(card(host), "Add")?.click());
    }
    pick(host, "claudeAgent::claude-opus-5-5");
    act(() => button(card(host), "Add")?.click());
    const allow = [...(card(host)?.querySelectorAll<HTMLButtonElement>("[data-backup-consent] button") ?? [])].find((b) => b.textContent?.startsWith("Allow "));
    act(() => allow?.click());
    expect(card(host)?.querySelectorAll("[data-backup-model]").length).toBe(4);
    const select = card(host)?.querySelector<HTMLSelectElement>('select[aria-label="Add a backup model"]');
    expect(select?.disabled).toBe(true);
    expect(select?.textContent).toContain("Up to 4 backup models");
    expect(button(card(host), "Add")?.disabled).toBe(true);
  });

  it("lists the host's backups and clears them with an empty list", async () => {
    const { transport, host } = await mount({ botModelPolicy: true }, { ...SCOUT, approvedFallbacks: [{ selection: { instanceId: "codex", model: "gpt-6.1-terra" } }] } as BotProfile);
    expect(card(host)?.querySelectorAll("[data-backup-model]").length).toBe(1);
    act(() => button(card(host), "Remove GPT-6.1 Terra")?.click());
    expect(card(host)?.querySelector('[data-backup-posture="ask"]')).not.toBeNull();
    act(() => button(card(host), "Save")?.click());
    expect(updates(transport).at(-1)).toEqual(expect.objectContaining({ type: "update_bot", botId: "scout", approvedFallbacks: [] }));
  });
});


