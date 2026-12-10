// @vitest-environment jsdom
// Bot Home's Channels row: Slack's state on the bot's computer and the button that opens Settings › Channels.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ value: null as unknown }));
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
  MobileBotActionChip: (p: { label: string; leading?: ReactNode; icon?: string; onPress?: () => void; testID?: string }) => (
    <button type="button" data-testid={p.testID} data-icon={p.icon} onClick={p.onPress}>{p.leading}{p.label}</button>
  ),
}));
vi.mock("../settings/useMobileSlackChannel", () => ({
  useMobileSlackChannel: () => ({ state: state.value, refresh: () => {}, run: async () => ({ ok: false }) }),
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

it("says Slack is set up on the desktop and Connect Slack opens Settings › Channels", async () => {
  state.value = { kind: "desktop_only", computer: "Studio" };
  const onOpen = vi.fn();
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={onOpen} />);
  expect(view.el.querySelector('[data-testid="bot-channels-slack-status"]')?.textContent).toBe("Set up in the desktop app");
  const button = view.el.querySelector<HTMLButtonElement>('[data-testid="bot-channels-open"]');
  expect(button?.textContent).toBe("Connect Slack");
  await act(async () => button?.click());
  expect(onOpen).toHaveBeenCalledTimes(1);
  await view.unmount();
});

it("marks the row and Connect Slack with Slack's logo, never the generic message glyph", async () => {
  state.value = { kind: "desktop_only", computer: "Studio" };
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={() => {}} />);
  expect(view.el.querySelector('[data-testid="bot-channels-icon-slack"]')?.hasAttribute("data-slack-logo")).toBe(true);
  expect(view.el.querySelector('[data-testid="bot-channels-open"] [data-slack-logo]')).not.toBeNull();
  expect(view.el.querySelector('[data-icon="message"]')).toBeNull();
  await view.unmount();
});

it("offers Manage Slack once the computer reports a configured connection", async () => {
  state.value = {
    kind: "ready", computer: "Studio", linkedUsers: [],
    config: { connectionId: "c", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false, authMode: "linked",
      unlinkedRuntimeModeCeiling: "approval-required", channelScope: "all", allowedChannelIds: [], botBindings: [], status: "connected" },
  };
  const view = await render(<MobileBotChannelsRow environmentId={null} onOpenChannels={() => {}} />);
  expect(view.el.querySelector('[data-testid="bot-channels-slack-status"]')?.textContent).toBe("Connected");
  expect(view.el.querySelector('[data-testid="bot-channels-open"]')?.textContent).toBe("Manage Slack");
  await view.unmount();
});

