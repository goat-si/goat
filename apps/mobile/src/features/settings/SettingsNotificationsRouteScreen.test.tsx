// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { title: string; children?: ReactNode }) => (
    <>
      <h1>{props.title}</h1>
      {props.children}
    </>
  ),
}));
vi.mock("./GoatBotLocalNotificationsSettings", () => ({
  GoatBotLocalNotificationsSettings: () => <section>Bot alerts on this device</section>,
}));
vi.mock("./HostNotificationSettingsSection", () => ({
  HostNotificationSettingsSection: () => <section>Delivery &amp; quiet hours</section>,
}));

import { SettingsNotificationsRouteScreen } from "./SettingsNotificationsRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("without GOAT Connect, Notifications holds the bot alert settings and nothing about an unshipped service", () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<SettingsNotificationsRouteScreen />));

  expect(container.querySelector("h1")?.textContent).toBe("Notifications");
  expect(container.textContent).toContain("Bot alerts on this device");
  expect(container.textContent).toContain("Delivery & quiet hours");
  expect(container.textContent).not.toMatch(/GOAT Connect|Tailscale|Unavailable/);
  act(() => root.unmount());
});
