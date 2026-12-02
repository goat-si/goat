// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("ChannelsSettingsMain", () => {
  it("groups Built-in (Slack) and External sidecars with a neutral planned badge in English and Korean", () => {
    setWebLocaleForTest("en");
    const host = mount(createElement(ChannelsSettingsMain));

    const badge = host.querySelector<HTMLElement>("[data-channels-planned-badge]");
    expect(badge?.textContent?.trim()).toBe("Channels, planned");

    const builtIn = host.querySelector<HTMLElement>('[data-channels-section="builtin"]');
    expect(builtIn).not.toBeNull();
    expect(builtIn?.textContent).toContain("Built-in (Slack)");
    expect(builtIn?.querySelector('[data-channel-card="slack"]')).not.toBeNull();
    expect(builtIn?.querySelector('[data-channel-card="telegram"]')).toBeNull();

    const sidecars = host.querySelector<HTMLElement>('[data-channels-section="sidecars"]');
    expect(sidecars).not.toBeNull();
    expect(sidecars?.textContent).toContain("External sidecars");
    expect(sidecars?.querySelector('[data-channel-card="telegram"]')).not.toBeNull();
    expect(sidecars?.querySelector('[data-channel-card="discord"]')).not.toBeNull();
    expect(host.querySelectorAll('button[role="switch"]')).toHaveLength(0);

    act(() => setWebLocaleForTest("ko"));
    expect(badge?.textContent?.trim()).toBe("채널, 지원 예정");
    expect(builtIn?.textContent).toContain("기본 제공 (Slack)");
    expect(sidecars?.textContent).toContain("외부 사이드카");
  });
});
