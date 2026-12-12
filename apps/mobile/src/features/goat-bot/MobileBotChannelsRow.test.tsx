// @vitest-environment jsdom
// Bot Home's Channels row: unified multi-platform (Slack, Discord, Telegram) state and legacy Slack fallback.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const channelsMock = vi.hoisted(() => ({
  state: null as unknown,
  legacySlack: { state: null as unknown, refresh: () => {}, run: async () => ({ ok: false }) },
}));

vi.mock("react-native", () => ({
  View: (p: { children?: ReactNode }) => <div>{p.children}</div>,
  Text: (p: { children?: ReactNode; testID?: string }) => <span data-testid={p.testID}>{p.children}</span>,
  Pressable: (p: { children?: ReactNode; onPress?: () => void; testID?: string }) => (
    <button type="button" data-testid={p.testID} onClick={p.onPress}>{p.children}</button>
  ),
}));

vi.mock("./MobileBotSvgChips", () => ({
  MobileBotSvgIcon: (p: { name: string }) => <i data-icon={p.name} />,
  MobileSlackLogo: (p: { testID?: string }) => <i data-slack-logo="" data-testid={p.testID} />,
  MobileDiscordLogo: (p: { testID?: string }) => <i data-discord-logo="" data-testid={p.testID} />,
  MobileTelegramLogo: (p: { testID?: string }) => <i data-telegram-logo="" data-testid={p.testID} />,
  MobileBotActionChip: (p: {
    label: string;
    leading?: ReactNode;
    icon?: string;
    onPress?: () => void;
    testID?: string;
  }) => (
    <button type="button" data-testid={p.testID} data-icon={p.icon} onClick={p.onPress}>
      {p.leading}
      {p.label}
    </button>
  ),
}));

vi.mock("../settings/useMobileBotChannels", () => ({
  useMobileBotChannels: () => ({
    state: channelsMock.state,
    legacySlack: channelsMock.legacySlack,
    refresh: () => {},
    run: async () => ({ ok: false }),
    connectPlatform: async () => ({ ok: false, errorCode: "cancelled", message: "Cancelled" }),
  }),
}));

import { MobileBotChannelsRow } from "./MobileBotChannelsRow";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

async function render(node: ReactNode) {
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  await act(async () => root.render(node));
  return { el, unmount: async () => { await act(async () => root.unmount()); el.remove(); } };
}

it("falls back to legacy Slack row on older hosts without botChannels", async () => {
  channelsMock.state = { kind: "legacy_slack", computer: "Studio" };
  channelsMock.legacySlack = {
    state: { kind: "desktop_only", computer: "Studio" },
    refresh: () => {},
    run: async () => ({ ok: false }),
  };
  const onOpen = vi.fn();
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={onOpen} />);
  expect(view.el.querySelector('[data-testid="bot-channels-slack-status"]')?.textContent).toBe(
    "Set up in the desktop app",
  );
  const button = view.el.querySelector<HTMLButtonElement>('[data-testid="bot-channels-open"]');
  expect(button?.textContent).toBe("Connect Slack");
  expect(view.el.querySelector('[data-testid="bot-channels-icon-slack"]')?.hasAttribute("data-slack-logo")).toBe(true);
  expect(view.el.querySelector('[data-icon="message"]')).toBeNull();
  await act(async () => button?.click());
  expect(onOpen).toHaveBeenCalledTimes(1);
  await view.unmount();
});

it("offers Manage Slack on legacy hosts once Slack is configured", async () => {
  channelsMock.state = { kind: "legacy_slack", computer: "Studio" };
  channelsMock.legacySlack = {
    state: {
      kind: "ready",
      computer: "Studio",
      linkedUsers: [],
      config: {
        connectionId: "c",
        enabled: true,
        hasAppToken: true,
        hasBotToken: true,
        hasSigningSecret: false,
        authMode: "linked",
        unlinkedRuntimeModeCeiling: "approval-required",
        channelScope: "all",
        allowedChannelIds: [],
        botBindings: [],
        status: "connected",
      },
    },
    refresh: () => {},
    run: async () => ({ ok: false }),
  };
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={() => {}} />);
  expect(view.el.querySelector('[data-testid="bot-channels-slack-status"]')?.textContent).toBe("Connected");
  expect(view.el.querySelector('[data-testid="bot-channels-open"]')?.textContent).toBe("Manage Slack");
  await view.unmount();
});

it("shows all 3 platform logos and Connect when unified botChannels has no connections", async () => {
  channelsMock.state = {
    kind: "ready",
    computer: "Studio",
    connections: [],
    linkedUsersByConnection: {},
  };
  const onOpen = vi.fn();
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={onOpen} />);
  expect(view.el.querySelector('[data-testid="bot-channels-icon-slack"]')?.hasAttribute("data-slack-logo")).toBe(true);
  expect(view.el.querySelector('[data-testid="bot-channels-icon-discord"]')?.hasAttribute("data-discord-logo")).toBe(true);
  expect(view.el.querySelector('[data-testid="bot-channels-icon-telegram"]')?.hasAttribute("data-telegram-logo")).toBe(true);
  expect(view.el.querySelector('[data-testid="bot-channels-status"]')?.textContent).toBe(
    "Connect Slack, Discord, or Telegram",
  );
  const button = view.el.querySelector<HTMLButtonElement>('[data-testid="bot-channels-open"]');
  expect(button?.textContent).toBe("Connect");
  await act(async () => button?.click());
  expect(onOpen).toHaveBeenCalledTimes(1);
  await view.unmount();
});

it("shows live connected count and Manage once any platform is connected", async () => {
  channelsMock.state = {
    kind: "ready",
    computer: "Studio",
    connections: [
      {
        connectionId: "slack-1",
        platform: "slack",
        mode: "oauthManaged",
        enabled: true,
        status: "connected",
        hasAppToken: false,
        hasBotToken: true,
        hasUserToken: false,
        hasSigningSecret: false,
        hasPublicKey: false,
        authMode: "linked",
        unlinkedRuntimeModeCeiling: "approval-required",
        channelScope: "all",
        allowedScopeIds: [],
        botBindings: [],
        attachmentCapability: { inboundDirect: false, outboundDirect: false },
      },
      {
        connectionId: "discord-1",
        platform: "discord",
        mode: "oauthManaged",
        enabled: true,
        status: "connected",
        hasAppToken: false,
        hasBotToken: true,
        hasUserToken: false,
        hasSigningSecret: false,
        hasPublicKey: true,
        authMode: "linked",
        unlinkedRuntimeModeCeiling: "approval-required",
        channelScope: "all",
        allowedScopeIds: [],
        botBindings: [],
        attachmentCapability: { inboundDirect: false, outboundDirect: false },
      },
    ],
    linkedUsersByConnection: {},
  };
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={() => {}} />);
  expect(view.el.querySelector('[data-testid="bot-channels-status"]')?.textContent).toBe("2 connected");
  expect(view.el.querySelector('[data-testid="bot-channels-open"]')?.textContent).toBe("Manage");
  await view.unmount();
});
