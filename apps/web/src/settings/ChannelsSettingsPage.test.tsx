// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import type { SlackChannelList, SlackHostPort, SlackHostSnapshot, SlackHostState } from "./slackHostAdapter.ts";
import type { SlackConnectionConfig, SlackSettingsSavePayload } from "./slackSettingsModel.ts";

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

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function config(overrides: Partial<SlackConnectionConfig> = {}): SlackConnectionConfig {
  return {
    connectionId: "slack-default",
    enabled: true,
    hasAppToken: true,
    hasBotToken: true,
    hasSigningSecret: false,
    teamId: "T0123",
    botUserId: "U0BOT",
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "approval-required",
    channelScope: "all",
    allowedChannelIds: [],
    botBindings: [],
    status: "connected",
    ...overrides,
  };
}

function port(
  state: SlackHostState,
  after: SlackHostSnapshot = { config: config(), linkedUsers: [] },
  channels: SlackChannelList = { kind: "unavailable" },
): SlackHostPort & {
  readonly save: ReturnType<typeof vi.fn>;
  readonly listChannels: ReturnType<typeof vi.fn>;
} {
  return {
    load: vi.fn(async () => state),
    save: vi.fn(async (_payload: SlackSettingsSavePayload) => after),
    testPing: vi.fn(async () => ({ ping: { ok: true, latencyMs: 12 }, snapshot: after })),
    reconnect: vi.fn(async () => after),
    disconnect: vi.fn(async () => after),
    generateLinkCode: vi.fn(async () => ({ code: { code: "ABCD-1234", expiresAt: "2026-12-04T18:00:00Z" }, snapshot: after })),
    unlinkUser: vi.fn(async () => after),
    listChannels: vi.fn(async (_connectionId?: string) => channels),
    saveToolOptIns: vi.fn(async () => after),
    saveUserToken: vi.fn(async () => after),
  };
}

describe("ChannelsSettingsMain", () => {
  it("says plainly when the host cannot run Slack and keeps the sidecars read-only", async () => {
    setWebLocaleForTest("en");
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: port({ kind: "unavailable" }) }));

    const slack = host.querySelector<HTMLElement>('[data-channel-card="slack"]');
    expect(slack?.textContent).toContain("Slack isn't available on this host.");
    expect(host.querySelector('[data-channel-open="slack"]')).toBeNull();
    const sidecars = host.querySelector<HTMLElement>('[data-channels-section="sidecars"]');
    expect(sidecars?.querySelector('[data-channel-card="telegram"]')?.textContent).toContain("Host connector not available yet");
    expect(sidecars?.querySelector('[data-channel-card="discord"]')).not.toBeNull();
    expect(host.querySelectorAll('button[role="switch"]')).toHaveLength(0);
  });

  it("opens the Slack settings page wired to the host: live status, save through the port, back", async () => {
    setWebLocaleForTest("en");
    const slackPort = port(
      { kind: "ready", config: config({ status: "reconnecting" }), linkedUsers: [] },
      { config: config({ status: "connected", authMode: "workspace" }), linkedUsers: [] },
    );
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort }));

    const card = host.querySelector<HTMLElement>('[data-channel-card="slack"]');
    expect(card?.textContent).toContain("Reconnecting");
    const manage = host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]');
    expect(manage?.textContent).toBe("Manage");
    await act(async () => manage?.click());

    const page = host.querySelector<HTMLElement>('[data-settings-page="slack"]');
    expect(page).not.toBeNull();
    const workspace = host.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    await act(async () => workspace?.click());
    const save = host.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => save?.click());
    expect(slackPort.save).toHaveBeenCalledTimes(1);
    expect(slackPort.save.mock.calls[0]?.[0]).toMatchObject({ connectionId: "slack-default", authMode: "workspace" });

    const back = host.querySelector<HTMLButtonElement>("[data-channels-back]");
    await act(async () => back?.click());
    expect(host.querySelector('[data-settings-page="slack"]')).toBeNull();
    expect(host.querySelector<HTMLElement>('[data-channel-card="slack"]')?.textContent).toContain("Connected");
  });

  it("fills the Slack page's channel picker from the host's list_channels", async () => {
    setWebLocaleForTest("en");
    const slackPort = port({ kind: "ready", config: config(), linkedUsers: [] }, undefined, {
      kind: "listed",
      channels: [{ id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true }],
    });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    await act(async () => { await Promise.resolve(); });
    expect(slackPort.listChannels).toHaveBeenCalledWith("slack-default");
    await act(async () => host.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]')?.click());
    expect(host.querySelector('[data-slack-channel-picker="allowlist"] button[data-slack-channel-option="C0ENGCORE01"]')).not.toBeNull();
  });

  it("offers Set up before the first save and shows the Korean copy", async () => {
    setWebLocaleForTest("ko");
    const host = await mount(
      createElement(ChannelsSettingsMain, { slackPort: port({ kind: "ready", config: null, linkedUsers: [] }) }),
    );
    expect(host.querySelector('[data-channel-open="slack"]')?.textContent).toBe("설정");
    expect(host.querySelector('[data-channel-card="slack"]')?.textContent).toContain("연결 안 됨");
    expect(host.querySelector('[data-channels-section="sidecars"]')?.textContent).toContain("외부 사이드카");
  });
});

