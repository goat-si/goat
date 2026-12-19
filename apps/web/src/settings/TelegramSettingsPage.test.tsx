// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import { setWebLocaleForTest } from "../i18n/index.ts";
import type { BotChannelHostPort } from "./botChannelHostAdapter.ts";
import { TelegramSettingsPage } from "./TelegramSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

async function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function telegramConn(overrides: Partial<ChannelConnectionConfig> = {}): ChannelConnectionConfig {
  return {
    connectionId: "tg-chat-1",
    platform: "telegram",
    mode: "oauthManaged",
    enabled: true,
    status: "connected",
    displayName: "@trygoat_ai_bot · Direct Chat",
    externalScopeId: "7001001",
    botHandle: "@trygoat_ai_bot",
    hasAppToken: false,
    hasBotToken: true,
    hasUserToken: false,
    hasSigningSecret: false,
    hasPublicKey: false,
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "full-access",
    channelScope: "all",
    allowedScopeIds: [],
    botBindings: [],
    attachmentCapability: { inboundDirect: false, outboundDirect: false },
    ...overrides,
  };
}

function makePort(overrides: Partial<BotChannelHostPort> = {}): BotChannelHostPort {
  return {
    sidecarsAvailable: vi.fn(async () => false),
    listSidecarSlots: vi.fn(async () => []),
    upsertSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    reconnectSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    stopAndRestartSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    removeSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    load: vi.fn(async () => ({ kind: "ready" as const, connections: [] })),
    listConnections: vi.fn(async () => []),
    getConnection: vi.fn(async () => ({
      connection: telegramConn(),
      linkedUsers: [{ externalUserId: "551122", goatAccountId: "acct_1", linkedAt: "2026-12-10T09:30:00Z", displayName: "@jun" }],
    })),
    startOAuth: vi.fn(async () => ({
      authorizeUrl: "https://t.me/trygoat_ai_bot?start=tg_state_1",
      state: "tg_state_1",
      expiresAtMs: Date.now() + 300_000,
      deepLinkBotHandle: "@trygoat_ai_bot",
      manualHandoffSupported: true,
    })),
    completeOAuth: vi.fn(async () => ({
      connection: telegramConn({ connectionId: "tg-chat-2" }),
      linkedUsers: [],
    })),
    configureByob: vi.fn(async () => ({
      connection: telegramConn({
        connectionId: "tg-byob-1",
        mode: "byob",
        displayName: "@my_goat_bot",
        botHandle: "@my_goat_bot",
        attachmentCapability: { inboundDirect: true, outboundDirect: true },
      }),
      linkedUsers: [],
    })),
    updateRouting: vi.fn(async () => ({ connection: telegramConn(), linkedUsers: [] })),
    testPing: vi.fn(async () => ({
      ping: { ok: true, ready: true, status: "connected" as const, message: "Connected", latencyMs: 15 },
    })),
    reconnect: vi.fn(async () => ({ connection: telegramConn(), linkedUsers: [] })),
    disconnect: vi.fn(async () => ({ connection: telegramConn({ status: "disabled", enabled: false }), linkedUsers: [] })),
    removeConnection: vi.fn(async (_p, connectionId) => ({ connectionId })),
    issueLinkCode: vi.fn(async () => ({
      code: "TG-8899",
      expiresAt: "2026-12-12T12:00:00Z",
      deepLinkUrl: "https://t.me/trygoat_ai_bot?start=TG-8899",
    })),
    unlinkUser: vi.fn(async () => ({ connection: telegramConn(), linkedUsers: [] })),
    listScopes: vi.fn(async () => [{ id: "-1001928374650", name: "GOAT Ops Group", isPrivate: true, isMember: true, kind: "supergroup" }]),
    ...overrides,
  };
}

describe("TelegramSettingsPage", () => {
  it("shows chat identity, topic restrictions and bounded history without implying managed uploads", async () => {
    setWebLocaleForTest("en");
    const host = await mount(createElement(TelegramSettingsPage, {
      port: makePort(),
      connections: [
        telegramConn({ displayName: "Field team", externalScopeId: "-100123", channelScope: "listed",
          allowedScopeIds: ["-100123:topic:32"] }),
        telegramConn({ connectionId: "custom-bot", externalScopeId: "", mode: "byob",
          attachmentCapability: { inboundDirect: true, outboundDirect: true } }),
      ],
      onUpsertConnection: vi.fn(),
      onRemoveConnection: vi.fn(),
    }));
    const card = host.querySelector('[data-channel-connection="tg-chat-1"]');
    for (const value of ["Field team", "Chat ID", "-100123", "@trygoat_ai_bot", "Connection ID", "tg-chat-1", "1-Click Deep-Link"]) {
      expect(card?.textContent).toContain(value);
    }
    const tools = card?.querySelector("[data-channel-owner-tools]");
    expect(tools?.textContent).toContain("Owner only");
    expect(tools?.textContent).toContain("Listed chats and topics only (1)");
    expect(tools?.textContent).toContain("recent messages received");
    expect(tools?.querySelector("button, input")).toBeNull();
    expect(card?.textContent).toContain("@BotFather");
    expect(card?.textContent).not.toContain("Direct inbound and outbound");
    const custom = host.querySelector('[data-channel-connection="custom-bot"]');
    expect(custom?.textContent).not.toContain("Chat ID");
    expect(custom?.textContent).toContain("Known chats only");
    expect(custom?.textContent).toContain("Direct inbound and outbound");
    expect(custom?.textContent).toContain("Tool uploads are limited to 10 MiB per file");
    expect(card?.textContent).not.toContain("10 MiB");
  });

  it("starts 1-Click deep-link for @trygoat_ai_bot, shows capability note, and completes handoff", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const onUpsert = vi.fn();
    const host = await mount(
      createElement(TelegramSettingsPage, {
        port,
        connections: [],
        onUpsertConnection: onUpsert,
        onRemoveConnection: vi.fn(),
      }),
    );

    expect(host.querySelector('[data-telegram-connect-deeplink]')?.textContent).toContain("@trygoat_ai_bot");
    expect(host.querySelector('[data-channel-capability="telegram"]')?.textContent).toContain("@BotFather");

    await act(async () => host.querySelector<HTMLButtonElement>('[data-telegram-connect-deeplink]')?.click());
    expect(port.startOAuth).toHaveBeenCalledWith({ platform: "telegram", clientSurface: "web" });
    expect(host.querySelector('[data-channel-oauth-pending="telegram"]')).not.toBeNull();

    const input = host.querySelector<HTMLInputElement>('[data-oauth-handoff-input]');
    if (input) await act(async () => setInputValue(input, "tg_handoff_99"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-oauth-handoff-submit]')?.click());

    expect(port.completeOAuth).toHaveBeenCalledWith({ platform: "telegram", state: "tg_state_1", handoffCode: "tg_handoff_99" });
    expect(onUpsert).toHaveBeenCalledWith(expect.objectContaining({ connectionId: "tg-chat-2" }));
  });

  it("generates /start CODE link command and verifies @BotFather BYOB token", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const onUpsert = vi.fn();
    const host = await mount(
      createElement(TelegramSettingsPage, {
        port,
        connections: [telegramConn()],
        availableBots: [{ id: "main", name: "GOAT" }],
        onUpsertConnection: onUpsert,
        onRemoveConnection: vi.fn(),
      }),
    );

    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-generate-link-code]')?.click());
    expect(host.querySelector('[data-channel-link-command]')?.textContent).toBe("/start TG-8899");

    // Expand @BotFather BYOB section
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-disclosure-toggle="telegram-byob"]')?.click());
    expect(host.querySelector('[data-telegram-botfather-steps]')?.textContent).toContain("@BotFather");

    const tokenInput = host.querySelector<HTMLInputElement>('[data-telegram-byob-token]');
    if (tokenInput) await act(async () => setInputValue(tokenInput, "123456789:ABCdef_fake_token"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-telegram-byob-save]')?.click());

    expect(port.configureByob).toHaveBeenCalledWith(
      expect.objectContaining({
        platform: "telegram",
        enabled: true,
        credentials: { botToken: "123456789:ABCdef_fake_token", clearCredentials: false },
      }),
    );
    expect(onUpsert).toHaveBeenCalledWith(expect.objectContaining({ connectionId: "tg-byob-1", mode: "byob" }));
  });

  it("supports multiple BYOB Telegram bots via Add another bot and renders Bot API 9.6 Managed Bots section", async () => {
    setWebLocaleForTest("en");
    const port = makePort({
      configureByob: vi.fn(async (input) => ({
        connection: telegramConn({
          connectionId: input.connectionId ?? "tg-byob-2",
          mode: "byob",
          displayName: "@second_goat_bot",
          botHandle: "@second_goat_bot",
        }),
        linkedUsers: [],
      })),
    });
    const onUpsert = vi.fn();
    const host = await mount(
      createElement(TelegramSettingsPage, {
        port,
        connections: [
          telegramConn({ connectionId: "tg-byob-1", mode: "byob", displayName: "@first_goat_bot" }),
        ],
        onUpsertConnection: onUpsert,
        onRemoveConnection: vi.fn(),
      }),
    );

    // Managed Bots (Bot API 9.6) disclosure
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[data-channel-disclosure-toggle="telegram-managed-bot"]')?.click(),
    );
    expect(host.querySelector('[data-telegram-managed-bot-description]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-telegram-managed-bot-launch]')?.click());
    expect(port.startOAuth).toHaveBeenCalledWith(expect.objectContaining({ platform: "telegram", clientSurface: "web" }));

    // Add another BYOB bot omits connectionId
    expect(host.querySelector('[data-byob-connection-row="tg-byob-1"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-byob-add-another="telegram"]')?.click());
    const tokenInput = host.querySelector<HTMLInputElement>('[data-telegram-byob-token]');
    if (tokenInput) await act(async () => setInputValue(tokenInput, "987654321:SECOND_fake_token"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-telegram-byob-save]')?.click());

    const callArg = (port.configureByob as ReturnType<typeof vi.fn>).mock.calls[0]?.[0];
    expect(callArg.platform).toBe("telegram");
    expect(callArg.connectionId).toBeUndefined();
    expect(onUpsert).toHaveBeenCalledWith(expect.objectContaining({ connectionId: "tg-byob-2" }));
  });
});
