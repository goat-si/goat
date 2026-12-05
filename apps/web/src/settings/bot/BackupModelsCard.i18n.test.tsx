// @vitest-environment jsdom
// S5c-C2 (PRD v3 §2.4 B1, bot-settings-spec §3.2 #2): Settings > Bots > Backup models. Default "Ask before switching"
// (no approvedFallbacks), at most four, another provider only after an explicit agreement recorded as consent, and nothing
// about backups sent to a host without host_status.botModelPolicy. Red-first: written before the card was mounted.
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.json";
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
afterEach(() => { setWebLocaleForTest(null); cleanup?.(); cleanup = null; restore?.(); restore = null; });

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

it("shows the backup model posture in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const { host } = await mount({});
  const card = host.querySelector('[data-bot-card="backup-models"]');
  expect(card?.textContent).toContain(ko["settings.bot.backups.title"]);
  expect(card?.textContent).toContain(ko["settings.bot.backups.postureTitle"]);
  expect(card?.textContent).toContain(ko["settings.bot.backups.unsupported"].replace("{name}", "Scout"));
});
