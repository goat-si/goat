// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import {
  SLACK_STATUS_POLL_INTERVAL_MS,
  createHostSlackSettingsClient,
  type SlackSettingsHostAdapter,
} from "./slackHostAdapter.ts";
import {
  DEFAULT_SLACK_AUTH_MODE,
  DEFAULT_SLACK_UNLINKED_RUNTIME_MODE,
  SETTINGS_SLACK_PATH,
  SlackSettingsMain,
  SlackSettingsPage,
  formatSlackConnectionError,
  formatSlackDeliveryError,
  isValidSlackChannelId,
  type SlackConnectionConfig,
  type SlackLinkCodeResult,
  type SlackLinkedUser,
  type SlackPingResult,
  type SlackSettingsSavePayload,
} from "./SlackSettingsPage.tsx";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", {
  configurable: true,
  value: true,
});

interface Harness {
  readonly container: HTMLDivElement;
  readonly root: Root;
  readonly cleanup: () => Promise<void>;
}

const activeHarnesses: Harness[] = [];

async function mount(node: ReactNode): Promise<Harness> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(node);
  });
  const harness: Harness = {
    container,
    root,
    cleanup: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
  activeHarnesses.push(harness);
  return harness;
}

afterEach(async () => {
  while (activeHarnesses.length > 0) {
    const harness = activeHarnesses.pop();
    if (harness) {
      await harness.cleanup();
    }
  }
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function setInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

function setSelectValue(select: HTMLSelectElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
  descriptor?.set?.call(select, value);
  select.dispatchEvent(new Event("change", { bubbles: true }));
}

function connectedConfig(overrides: Partial<SlackConnectionConfig> = {}): SlackConnectionConfig {
  return {
    connectionId: "slack-main",
    enabled: true,
    hasAppToken: true,
    hasBotToken: true,
    hasSigningSecret: false,
    teamId: "T01WORKSPACE",
    botUserId: "U01BOTUSER",
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "approval-required",
    channelScope: "all",
    allowedChannelIds: [],
    botBindings: [],
    status: "connected",
    lease: {
      connectionId: "slack-main",
      leaseKey: "slack.socket/slack-main",
      holderMachineId: "mac-studio-01",
      leaseSeq: 42,
      acquiredAtMs: 1730000000000,
      expiresAtMs: 1730000060000,
      active: true,
    },
    ...overrides,
  };
}

function makeFakeHostClient(
  connection: "open" | "closed" | "connecting",
  handler: (body: Record<string, unknown>) => Promise<{
    readonly ok: boolean;
    readonly value?: Record<string, unknown>;
    readonly error?: { readonly code: string; readonly reason?: string; readonly message?: string };
  }>,
): { readonly client: HostClient; readonly calls: Array<Record<string, unknown>> } {
  const calls: Array<Record<string, unknown>> = [];
  const fake = {
    getSnapshot: () => ({ connection }),
    command: async (body: CommandBody): Promise<CommandResult> => {
      const record = body as unknown as Record<string, unknown>;
      calls.push(record);
      const reply = await handler(record);
      return { type: "command_result", reqId: "req-1", ...reply } as unknown as CommandResult;
    },
  };
  return { client: fake as unknown as HostClient, calls };
}

describe("SlackSettingsPage", () => {
  it("exports canonical route path and safe default policy constants", () => {
    expect(SETTINGS_SLACK_PATH).toBe("/settings/slack");
    expect(DEFAULT_SLACK_AUTH_MODE).toBe("linked");
    expect(DEFAULT_SLACK_UNLINKED_RUNTIME_MODE).toBe("approval-required");
    expect(isValidSlackChannelId("C0123456789")).toBe(true);
    expect(isValidSlackChannelId("G9876543210")).toBe(true);
    expect(isValidSlackChannelId("#general")).toBe(false);
    expect(formatSlackConnectionError(["xoxb", "secret", "leak"].join("-"))).not.toContain("xoxb-");
    expect(
      formatSlackDeliveryError({ code: "not_in_channel", at: "2026-12-01T00:00:00Z", channelId: "C0123456789" }),
    ).toContain("C0123456789");
  });

  it("renders loading skeleton and load error with retry callback", async () => {
    const loadingView = await mount(<SlackSettingsPage config={null} loading />);
    const loadingEl = loadingView.container.querySelector('[data-slack-loading=""]');
    expect(loadingEl).not.toBeNull();
    expect(loadingEl?.getAttribute("role")).toBe("status");
    expect(loadingEl?.getAttribute("aria-busy")).toBe("true");
    await loadingView.cleanup();

    const onRetryLoad = vi.fn();
    const errorView = await mount(
      <SlackSettingsPage
        config={null}
        loadError="Host did not respond within 5 seconds."
        onRetryLoad={onRetryLoad}
      />,
    );
    const errorBox = errorView.container.querySelector('[data-slack-load-error=""]');
    expect(errorBox?.getAttribute("role")).toBe("alert");
    expect(errorBox?.textContent).toContain("Host did not respond within 5 seconds.");
    const retryBtn = errorView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Retry loading Slack settings"]',
    );
    expect(retryBtn).not.toBeNull();
    await act(async () => {
      retryBtn?.click();
    });
    expect(onRetryLoad).toHaveBeenCalledTimes(1);
  });

  it("renders unconfigured empty state defaulting to linked auth mode and guides setup", async () => {
    const { container } = await mount(<SlackSettingsMain />);
    expect(container.querySelector('[data-slack-empty-onboarding=""]')?.textContent).toContain(
      "App-Level Token (xapp-)",
    );
    const linkedRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="linked"]');
    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    expect(linkedRadio?.getAttribute("aria-checked")).toBe("true");
    expect(workspaceRadio?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('[data-unlinked-ceiling-panel=""]')).toBeNull();
  });

  it("renders connecting, reconnecting, connected, and error states without blue status dots", async () => {
    const { container, root } = await mount(<SlackSettingsPage config={connectedConfig({ status: "connecting" })} />);
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Connecting");
    expect(container.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("amber");
    expect(container.querySelector('[data-dot="blue"]')).toBeNull();

    await act(async () => {
      root.render(<SlackSettingsPage config={connectedConfig({ status: "reconnecting" })} />);
    });
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Reconnecting");
    expect(container.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("amber");

    const errorConfig = connectedConfig({
      status: "error",
      lastError: "token_revoked",
      lastDeliveryError: {
        code: "not_in_channel",
        at: "2026-12-01T12:00:00Z",
        channelId: "C0123456789",
      },
    });
    await act(async () => {
      root.render(<SlackSettingsPage config={errorConfig} />);
    });
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Error");
    expect(container.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("red");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T01WORKSPACE");
    expect(container.querySelector('[data-slack-bot-user-id=""]')?.textContent).toContain("U01BOTUSER");

    const leaseEl = container.querySelector('[data-slack-lease-info=""]');
    expect(leaseEl?.textContent).toContain("Active host");
    expect(leaseEl?.textContent).toContain("mac-studio-01");
    expect(leaseEl?.textContent).not.toContain("lease seq");

    const connErr = container.querySelector('[data-slack-connection-error=""]');
    expect(connErr?.getAttribute("role")).toBe("alert");
    expect(connErr?.textContent).toContain("Slack revoked the bot token");

    const deliveryErr = container.querySelector('[data-slack-delivery-error=""]');
    expect(deliveryErr?.getAttribute("role")).toBe("alert");
    expect(deliveryErr?.textContent).toContain("Invite the bot to C0123456789");
  });

  it("switches auth mode to workspace, defaults unlinked limit to approval-required, and saves policy", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onSave={onSave} />);

    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    expect(workspaceRadio).not.toBeNull();
    await act(async () => {
      workspaceRadio?.click();
    });

    const ceilingSelect = container.querySelector<HTMLSelectElement>(
      'select[aria-label="Permission limit for unlinked members"]',
    );
    expect(ceilingSelect).not.toBeNull();
    expect(ceilingSelect?.value).toBe("approval-required");

    await act(async () => {
      if (ceilingSelect) setSelectValue(ceilingSelect, "auto-accept-edits");
    });

    const saveBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => {
      saveBtn?.click();
    });

    expect(onSave).toHaveBeenCalledTimes(1);
    const payload = onSave.mock.calls[0]?.[0];
    expect(payload).toEqual({
      connectionId: "slack-main",
      enabled: true,
      authMode: "workspace",
      unlinkedRuntimeModeCeiling: "auto-accept-edits",
      channelScope: "all",
      allowedChannelIds: [],
      botBindings: [],
    });
    expect(payload?.credentials).toBeUndefined();
    expect(container.querySelector('[data-slack-save-status=""]')?.textContent).toContain("Slack settings saved.");
  });

  it("enforces write-only masked credentials, omits blank fields, allows typed-only reveal, and supports two-step clear", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const config = connectedConfig({ hasAppToken: true, hasBotToken: true, hasSigningSecret: true });
    const { container } = await mount(<SlackSettingsPage config={config} onSave={onSave} />);

    expect(container.querySelector('[data-credential-stored="appToken"]')?.textContent).toBe("Stored");
    expect(container.querySelector('[data-credential-stored="botToken"]')?.textContent).toBe("Stored");
    expect(container.querySelector('[data-credential-stored="signingSecret"]')?.textContent).toBe("Stored");

    const inputs = [...container.querySelectorAll<HTMLInputElement>('input[type="password"]')];
    expect(inputs.length).toBe(3);
    for (const input of inputs) {
      expect(input.value).toBe("");
      expect(input.placeholder).toContain("stored");
    }
    expect(container.querySelector('button[aria-label^="Show typed"]')).toBeNull();

    const botInput = inputs[1];
    expect(botInput).toBeDefined();
    await act(async () => {
      const newBotToken = ["xoxb", "new", "session", "token"].join("-");
      if (botInput) setInputValue(botInput, newBotToken);
    });

    const showBotBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Show typed Bot User OAuth Token"]',
    );
    expect(showBotBtn).not.toBeNull();
    await act(async () => {
      showBotBtn?.click();
    });
    expect(botInput?.type).toBe("text");

    const saveBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => {
      saveBtn?.click();
    });

    const expectedBotToken = ["xoxb", "new", "session", "token"].join("-");
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]?.credentials).toEqual({ botToken: expectedBotToken });
    expect(botInput?.value).toBe("");
    expect(container.textContent).not.toContain(expectedBotToken);

    const clearTrigger = container.querySelector<HTMLButtonElement>('button[aria-label="Clear saved credentials"]');
    await act(async () => {
      clearTrigger?.click();
    });
    expect(container.querySelector('[data-clear-credentials-confirm=""]')).not.toBeNull();

    const cancelClear = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Cancel clearing saved credentials"]',
    );
    await act(async () => {
      cancelClear?.click();
    });
    expect(container.querySelector('[data-clear-credentials-confirm=""]')).toBeNull();
    expect(onSave).toHaveBeenCalledTimes(1);

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Clear saved credentials"]')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Confirm clearing saved credentials"]')?.click();
    });

    expect(onSave).toHaveBeenCalledTimes(2);
    expect(onSave.mock.calls[1]?.[0]).toMatchObject({
      connectionId: "slack-main",
      enabled: false,
      credentials: { clearCredentials: true },
    });
  });

  it("validates token prefixes and prevents enabling without stored or typed tokens", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={null} onSave={onSave} />);

    const toggle = container.querySelector<HTMLButtonElement>('button[role="switch"]');
    await act(async () => {
      toggle?.click();
    });
    const saveBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => {
      saveBtn?.click();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Add both an App-Level Token");

    const passwordInputs = [...container.querySelectorAll<HTMLInputElement>('input[type="password"]')];
    await act(async () => {
      if (passwordInputs[0]) setInputValue(passwordInputs[0], "bad-prefix");
    });
    await act(async () => {
      saveBtn?.click();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("xapp-");
  });

  it("manages channel allowlist and channel-to-bot bindings with validation and duplicate guard", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(
      <SlackSettingsPage
        config={connectedConfig()}
        availableBots={[
          { id: "bot-ops", name: "Ops Bot" },
          { id: "bot-review", name: "Review Bot" },
        ]}
        onSave={onSave}
      />,
    );

    const listedScope = container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]');
    await act(async () => {
      listedScope?.click();
    });

    const allowInput = container.querySelector<HTMLInputElement>('input[aria-label="Add allowed Slack channel ID"]');
    const addChannelBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Add allowed channel"]');

    await act(async () => {
      if (allowInput) setInputValue(allowInput, "#general");
    });
    await act(async () => {
      addChannelBtn?.click();
    });
    expect(container.textContent).toContain("starting with C or G");

    await act(async () => {
      if (allowInput) setInputValue(allowInput, "c0123456789, G9988776655");
    });
    await act(async () => {
      addChannelBtn?.click();
    });
    expect(container.textContent).toContain("C0123456789");
    expect(container.textContent).toContain("G9988776655");

    const removeG = container.querySelector<HTMLButtonElement>('button[aria-label="Remove channel G9988776655"]');
    await act(async () => {
      removeG?.click();
    });
    expect(container.textContent).not.toContain("G9988776655");

    const expandBindings = [...container.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")].find((btn) =>
      btn.textContent?.includes("Channel bot bindings"),
    );
    expect(expandBindings?.getAttribute("aria-expanded")).toBe("false");
    await act(async () => {
      expandBindings?.click();
    });
    expect(expandBindings?.getAttribute("aria-expanded")).toBe("true");

    const bindChannelInput = container.querySelector<HTMLInputElement>('input[aria-label="Binding channel ID"]');
    const bindBotSelect = container.querySelector<HTMLSelectElement>('select[aria-label="Binding bot"]');
    const addBindingBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Add channel bot binding"]');

    await act(async () => {
      if (bindChannelInput) setInputValue(bindChannelInput, "C0123456789");
      if (bindBotSelect) setSelectValue(bindBotSelect, "bot-review");
    });
    await act(async () => {
      addBindingBtn?.click();
    });
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    expect(container.textContent).toContain("Review Bot (bot-review)");

    await act(async () => {
      if (bindChannelInput) setInputValue(bindChannelInput, "C0123456789");
    });
    await act(async () => {
      addBindingBtn?.click();
    });
    expect(container.textContent).toContain("Channel C0123456789 already has a bot binding.");
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");

    const saveBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => {
      saveBtn?.click();
    });
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]).toMatchObject({
      channelScope: "listed",
      allowedChannelIds: ["C0123456789"],
      botBindings: [{ channelId: "C0123456789", botId: "bot-review" }],
    });
  });

  it("handles Test ping, Reconnect, Disconnect, save retry, and freeform bot binding reset", async () => {
    const onTestPing = vi
      .fn<(id: string) => Promise<SlackPingResult>>()
      .mockResolvedValueOnce({ ok: true, latencyMs: 38, teamName: "CoreOps", botUserId: "U01BOTUSER" })
      .mockResolvedValueOnce({ ok: false, message: "Socket Mode handshake timed out." });
    const onReconnect = vi.fn<(id: string) => Promise<void>>().mockResolvedValue(undefined);
    const onDisconnect = vi.fn<(id: string) => Promise<void>>().mockResolvedValue(undefined);
    const onSave = vi
      .fn<(patch: SlackSettingsSavePayload) => Promise<void>>()
      .mockRejectedValueOnce(new Error("Host disk full"))
      .mockResolvedValueOnce(undefined);

    const { container } = await mount(
      <SlackSettingsPage
        config={connectedConfig({ botBindings: [{ channelId: "C01EXISTING1", botId: "bot-alpha" }] })}
        onSave={onSave}
        onTestPing={onTestPing}
        onReconnect={onReconnect}
        onDisconnect={onDisconnect}
      />,
    );

    const pingBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Test Slack connection"]');
    await act(async () => {
      pingBtn?.click();
    });
    expect(onTestPing).toHaveBeenCalledWith("slack-main");
    const feedback = container.querySelector('[data-slack-action-feedback=""]');
    expect(feedback?.getAttribute("role")).toBe("status");
    expect(feedback?.textContent).toContain("Connected in 38 ms");
    expect(feedback?.textContent).toContain("CoreOps");

    await act(async () => {
      pingBtn?.click();
    });
    expect(container.querySelector('[data-slack-action-feedback=""]')?.getAttribute("role")).toBe("alert");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Reconnect Slack"]')?.click();
    });
    expect(onReconnect).toHaveBeenCalledWith("slack-main");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Disconnect Slack"]')?.click();
    });
    expect(onDisconnect).toHaveBeenCalledWith("slack-main");

    // Remove binding -> dirty -> Reset restores it
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Remove binding for C01EXISTING1"]')?.click();
    });
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("0 / 100");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Reset unsaved Slack changes"]')?.click();
    });
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");

    // Save error then retry
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[role="switch"]')?.click();
    });
    const saveBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => {
      saveBtn?.click();
    });
    expect(container.textContent).toContain("Host disk full");

    await act(async () => {
      saveBtn?.click();
    });
    expect(onSave).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-slack-save-status=""]')?.textContent).toContain("Slack settings saved.");
  });

  it("preserves typed tokens and unsaved edits across live updates with zero render-phase setState warnings", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const initial = connectedConfig({
      status: "connecting",
      lease: {
        connectionId: "slack-main",
        leaseKey: "slack.socket/slack-main",
        holderMachineId: "mac-studio-01",
        leaseSeq: 10,
        active: false,
      },
    });
    const { container, root } = await mount(<SlackSettingsPage config={initial} />);

    const appInput = container.querySelector<HTMLInputElement>('input[type="password"]');
    await act(async () => {
      if (appInput) setInputValue(appInput, ["xapp", "partial", "half"].join("-"));
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.click();
    });

    const liveUpdated = connectedConfig({
      status: "connected",
      teamId: "T02LIVEWORK",
      botUserId: "U02LIVEBOT",
      lease: {
        connectionId: "slack-main",
        leaseKey: "slack.socket/slack-main",
        holderMachineId: "mac-studio-01",
        leaseSeq: 11,
        active: true,
      },
    });
    await act(async () => {
      root.render(<SlackSettingsPage config={liveUpdated} />);
    });

    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Connected");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T02LIVEWORK");
    expect(appInput?.value).toBe(["xapp", "partial", "half"].join("-"));
    expect(
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked"),
    ).toBe("true");

    // Background settings refresh while dirty keeps typed token & unsaved draft
    const backgroundRefresh = connectedConfig({
      ...liveUpdated,
      channelScope: "listed",
      allowedChannelIds: ["C0999999999"],
    });
    await act(async () => {
      root.render(<SlackSettingsPage config={backgroundRefresh} />);
    });
    expect(appInput?.value).toBe(["xapp", "partial", "half"].join("-"));
    expect(
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked"),
    ).toBe("true");

    // Switching to a different connectionId resets draft and clears typed creds in place
    const otherConnection = connectedConfig({
      connectionId: "slack-secondary",
      authMode: "linked",
    });
    await act(async () => {
      root.render(<SlackSettingsPage config={otherConnection} />);
    });
    expect(appInput?.value).toBe("");
    expect(
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="linked"]')?.getAttribute("aria-checked"),
    ).toBe("true");
    expect(errorSpy).not.toHaveBeenCalled();
  });

  it("renders account linking panel, generates link code with retry, shows linked users, and unlinks", async () => {
    const onGenerateLinkCode = vi
      .fn<(connectionId: string) => Promise<SlackLinkCodeResult>>()
      .mockRejectedValueOnce(new Error("Host temporarily unavailable"))
      .mockResolvedValueOnce({ code: "GOAT-7X9K", expiresAt: "2026-12-01T12:15:00Z" });
    const onUnlinkUser = vi
      .fn<(connectionId: string, slackUserId: string) => Promise<void>>()
      .mockResolvedValue(undefined);

    const { container, root } = await mount(
      <SlackSettingsPage
        config={connectedConfig()}
        linkedUsers={[]}
        onGenerateLinkCode={onGenerateLinkCode}
        onUnlinkUser={onUnlinkUser}
      />,
    );

    expect(container.querySelector('[data-slack-linked-empty=""]')?.textContent).toContain("link <CODE>");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Generate Slack link code"]')?.click();
    });
    expect(container.querySelector('[data-slack-link-code-error=""]')?.textContent).toContain(
      "Host temporarily unavailable",
    );

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Retry generating Slack link code"]')?.click();
    });
    const codeBox = container.querySelector('[data-slack-link-code=""]');
    expect(codeBox?.textContent).toContain("GOAT-7X9K");
    expect(codeBox?.textContent).toContain("link GOAT-7X9K");

    const users: SlackLinkedUser[] = [
      { slackUserId: "U01ALICE", displayName: "Alice", goatAccountId: "acct-alice", linkedAt: "2026-12-01" },
      { slackUserId: "U02BOB", goatAccountId: "acct-bob" },
    ];
    await act(async () => {
      root.render(
        <SlackSettingsPage
          config={connectedConfig()}
          linkedUsers={users}
          onGenerateLinkCode={onGenerateLinkCode}
          onUnlinkUser={onUnlinkUser}
        />,
      );
    });
    expect(container.querySelector('[data-slack-linked-count=""]')?.textContent).toBe("2 linked");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Unlink Slack user U01ALICE"]')?.click();
    });
    expect(onUnlinkUser).toHaveBeenCalledWith("slack-main", "U01ALICE");
  });

  it("confirm clear credentials submits saved baseline without saving unrelated unsaved edits", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(
      <SlackSettingsPage config={connectedConfig({ authMode: "linked" })} onSave={onSave} />,
    );

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Clear saved credentials"]')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Confirm clearing saved credentials"]')?.click();
    });

    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]).toEqual({
      connectionId: "slack-main",
      enabled: false,
      authMode: "linked",
      unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all",
      allowedChannelIds: [],
      botBindings: [],
      credentials: { clearCredentials: true },
    });
  });

  it("implements WAI-ARIA roving tabIndex and arrow-key focus navigation on radiogroups, with zero 11px text or brightness filter", async () => {
    const { container } = await mount(<SlackSettingsPage config={connectedConfig({ hasSigningSecret: true })} />);

    expect(container.querySelectorAll("[title]")).toHaveLength(0);
    const styleText = container.querySelector("style")?.textContent ?? "";
    expect(styleText).not.toContain("brightness(0.97)");
    expect(styleText).toContain("--goat2-focus-ring");

    // Verify no inline 11px text anywhere on SlackSettingsPage
    for (const el of container.querySelectorAll<HTMLElement>("*")) {
      expect(el.style.fontSize).not.toBe("11px");
    }

    // Auth mode radiogroup roving tabIndex + ArrowDown / ArrowUp
    const linkedRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="linked"]');
    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    expect(linkedRadio?.tabIndex).toBe(0);
    expect(workspaceRadio?.tabIndex).toBe(-1);

    linkedRadio?.focus();
    await act(async () => {
      linkedRadio?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(workspaceRadio?.getAttribute("aria-checked")).toBe("true");
    expect(workspaceRadio?.tabIndex).toBe(0);
    expect(linkedRadio?.tabIndex).toBe(-1);
    expect(document.activeElement).toBe(workspaceRadio);

    await act(async () => {
      workspaceRadio?.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(linkedRadio?.getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(linkedRadio);

    // Channel scope radiogroup roving tabIndex + ArrowRight / ArrowLeft
    const allRadio = container.querySelector<HTMLButtonElement>('button[data-channel-scope="all"]');
    const listedRadio = container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]');
    expect(allRadio?.tabIndex).toBe(0);
    expect(listedRadio?.tabIndex).toBe(-1);

    allRadio?.focus();
    await act(async () => {
      allRadio?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(listedRadio?.getAttribute("aria-checked")).toBe("true");
    expect(listedRadio?.tabIndex).toBe(0);
    expect(allRadio?.tabIndex).toBe(-1);
    expect(document.activeElement).toBe(listedRadio);
  });

  it("renders Korean localization via webT and switches cleanly between EN and KO", async () => {
    setWebLocaleForTest("ko");
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} />);

    expect(container.textContent).toContain("연결 상태");
    expect(container.textContent).toContain("계정 및 접근 정책");
    expect(container.textContent).toContain("연결된 계정만 허용 (기본값)");
    expect(container.textContent).toContain("인증 토큰");
    expect(container.textContent).toContain("채널 범위 및 봇 연결");
    expect(container.textContent).toContain("설정 저장");
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("연결됨");
  });
});

describe("slackHostAdapter (all 7 WS RPCs + error states)", () => {
  it("roundtrips all 7 Slack WS RPCs and strips unexpected secret fields", async () => {
    const conn = connectedConfig();
    const { client, calls } = makeFakeHostClient("open", async (body) => {
      switch (body.type) {
        case "slack_get_settings":
          return { ok: true, value: { connection: { ...conn, appToken: "SHOULD_NOT_LEAK" }, connections: [conn], linkedUsers: [{ slackUserId: "U01A", displayName: "Minji", goatAccountId: "acct-1" }] } };
        case "slack_save_settings":
          return { ok: true, value: { connection: { ...conn, authMode: body.authMode }, linkedUsers: [] } };
        case "slack_test_ping":
          return { ok: true, value: { ok: true, latencyMs: 24, teamName: "CoreOps", botUserId: "U01BOTUSER" } };
        case "slack_reconnect":
          return { ok: true, value: { connection: { ...conn, status: "connecting" } } };
        case "slack_disconnect":
          return { ok: true, value: { connection: { ...conn, enabled: false, status: "disabled" } } };
        case "slack_generate_link_code":
          return { ok: true, value: { code: "GOAT-4K2M", expiresAt: "2026-12-02T15:00:00Z" } };
        case "slack_unlink_user":
          return { ok: true, value: { unlinked: true, linkedUsers: [] } };
        default:
          return { ok: false, error: { code: "bad_frame", message: "unknown" } };
      }
    });

    const adapter = createHostSlackSettingsClient(client);
    const loaded = await adapter.getSettings("slack-main");
    expect(loaded.ok).toBe(true);
    if (loaded.ok) {
      expect(loaded.connection?.connectionId).toBe("slack-main");
      expect("appToken" in (loaded.connection ?? {})).toBe(false);
      expect(loaded.linkedUsers).toHaveLength(1);
    }
    const saved = await adapter.saveSettings({
      connectionId: "slack-main", enabled: true, authMode: "workspace", unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all", allowedChannelIds: [], botBindings: [],
    });
    expect(saved.ok && saved.connection.authMode).toBe("workspace");
    const ping = await adapter.testPing("slack-main");
    expect(ping.ok && ping.result.latencyMs).toBe(24);
    const rec = await adapter.reconnect("slack-main");
    expect(rec.ok && rec.connection.status).toBe("connecting");
    const disc = await adapter.disconnect("slack-main");
    expect(disc.ok && disc.connection.status).toBe("disabled");
    const code = await adapter.generateLinkCode("slack-main", "acct-1");
    expect(code.ok && code.result.code).toBe("GOAT-4K2M");
    const unlink = await adapter.unlinkUser("U01A", "slack-main");
    expect(unlink.ok && unlink.unlinked && unlink.linkedUsers.length === 0).toBe(true);
    expect(calls.map((c) => c.type)).toEqual([
      "slack_get_settings", "slack_save_settings", "slack_test_ping", "slack_reconnect",
      "slack_disconnect", "slack_generate_link_code", "slack_unlink_user",
    ]);
  });

  it("handles null, disconnected, unsupported, error, and localized EN/KO malformed host responses", async () => {
    expect(await createHostSlackSettingsClient(null).getSettings()).toEqual({ ok: false, kind: "disconnected" });

    const { client: closedClient } = makeFakeHostClient("closed", async () => ({ ok: true }));
    expect(await createHostSlackSettingsClient(closedClient).testPing("slack-main")).toEqual({ ok: false, kind: "disconnected" });

    const { client: unsupportedClient } = makeFakeHostClient("open", async () => ({
      ok: false, error: { code: "bad_frame", reason: "not_available", message: "Unsupported command" },
    }));
    expect(await createHostSlackSettingsClient(unsupportedClient).getSettings()).toEqual({
      ok: false, kind: "unavailable", message: "Unsupported command",
    });

    const { client: errorClient } = makeFakeHostClient("open", async () => ({
      ok: false, error: { code: "internal", message: "Storage write failed" },
    }));
    expect(await createHostSlackSettingsClient(errorClient).reconnect("slack-main")).toEqual({
      ok: false, kind: "error", message: "Storage write failed",
    });

    // Malformed host payloads return localized error strings in both EN and KO
    const { client: badPayloadClient } = makeFakeHostClient("open", async () => ({ ok: true, value: {} }));
    const { client: emptyValueClient } = makeFakeHostClient("open", async () => ({ ok: true }));
    const enBad = createHostSlackSettingsClient(badPayloadClient);
    expect(await createHostSlackSettingsClient(emptyValueClient).unlinkUser("U01A")).toMatchObject({ ok: false, message: "Unexpected response from host." });
    expect(await enBad.testPing("slack-main")).toMatchObject({ ok: false, message: "Unexpected ping response from host." });
    expect(await enBad.reconnect("slack-main")).toMatchObject({ ok: false, message: "Unexpected Slack connection payload from host." });
    expect(await enBad.generateLinkCode("slack-main")).toMatchObject({ ok: false, message: "Unexpected link code response from host." });

    setWebLocaleForTest("ko");
    const koBad = createHostSlackSettingsClient(badPayloadClient);
    expect(await createHostSlackSettingsClient(emptyValueClient).unlinkUser("U01A")).toMatchObject({ ok: false, message: "호스트에서 예상하지 못한 응답을 받았어요." });
    expect(await koBad.testPing("slack-main")).toMatchObject({ ok: false, message: "호스트에서 예상하지 못한 연결 테스트 응답을 받았어요." });
    expect(await koBad.reconnect("slack-main")).toMatchObject({ ok: false, message: "호스트에서 올바르지 않은 Slack 연결 정보를 받았어요." });
    expect(await koBad.generateLinkCode("slack-main")).toMatchObject({ ok: false, message: "호스트에서 예상하지 못한 연결 코드 응답을 받았어요." });
    const koView = await mount(<SlackSettingsMain adapter={koBad} />);
    await act(async () => {
      koView.container.querySelector<HTMLButtonElement>('button[aria-label="Slack 설정 저장"]')?.click();
    });
    expect(koView.container.textContent).toContain("호스트에서 올바르지 않은 Slack 연결 정보를 받았어요.");
  });
});

describe("SlackSettingsMain & ChannelsSettingsMain breadcrumb drill-in", () => {
  it("loads live config via adapter, wires mutations, and navigates Settings > Channels > Slack breadcrumb", async () => {
    const liveConn = connectedConfig({ status: "connected", teamId: "T99LIVE" });
    const adapter: SlackSettingsHostAdapter = {
      getSettings: vi.fn().mockResolvedValue({ ok: true, connection: liveConn, connections: [liveConn], linkedUsers: [{ slackUserId: "U01MINJI", displayName: "Minji", goatAccountId: "acct-minji" }] }),
      saveSettings: vi.fn().mockResolvedValue({ ok: true, connection: { ...liveConn, authMode: "workspace" }, linkedUsers: [{ slackUserId: "U01MINJI", displayName: "Minji", goatAccountId: "acct-minji" }] }),
      testPing: vi.fn().mockResolvedValue({ ok: true, result: { ok: true, latencyMs: 19, teamName: "LiveTeam" } }),
      reconnect: vi.fn().mockResolvedValue({ ok: true, connection: { ...liveConn, status: "connecting" } }),
      disconnect: vi.fn().mockResolvedValue({ ok: true, connection: { ...liveConn, enabled: false, status: "disabled" } }),
      generateLinkCode: vi.fn().mockResolvedValue({ ok: true, result: { code: "GOAT-9Z1Q", expiresAt: "2026-12-02T16:00:00Z" } }),
      unlinkUser: vi.fn().mockResolvedValue({ ok: true, unlinked: true, linkedUsers: [] }),
    };

    const onChannelChange = vi.fn();
    const { container } = await mount(<ChannelsSettingsMain slackAdapter={adapter} onChannelChange={onChannelChange} />);
    const slackCard = container.querySelector('[data-channel-card="slack"]');
    expect(slackCard?.textContent).toContain("Connected");
    expect(slackCard?.textContent).toContain("T99LIVE");
    expect(container.querySelector('[data-channel-card="telegram"]')?.textContent).toContain("Coming soon");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-channel-configure="slack"]')?.click();
    });
    expect(onChannelChange).toHaveBeenCalledWith("slack");

    const breadcrumb = container.querySelector('[data-channels-breadcrumb=""]');
    expect(breadcrumb?.tagName).toBe("NAV");
    expect(breadcrumb?.textContent).toContain("Settings");
    expect(breadcrumb?.textContent).toContain("Channels");
    expect(breadcrumb?.textContent).toContain("Slack");
    expect(container.querySelector('[data-slack-linked-count=""]')?.textContent).toBe("1 linked");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Unlink Slack user U01MINJI"]')?.click();
    });
    expect(adapter.unlinkUser).toHaveBeenCalledWith("U01MINJI", "slack-main");
    expect(container.querySelector('[data-slack-linked-count=""]')?.textContent).toBe("0 linked");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-channels-breadcrumb-back=""]')?.click();
    });
    expect(onChannelChange).toHaveBeenCalledWith(null);
    expect(container.querySelector('[data-settings-page="channels"]')).not.toBeNull();
  });

  it("polls live Slack status periodically without resetting unsaved edits or typed tokens, and pauses while hidden", async () => {
    vi.useFakeTimers();
    const first = connectedConfig({ status: "connecting", authMode: "linked" });
    const updated = connectedConfig({
      status: "error", authMode: "linked", lastError: "token_revoked",
      lastDeliveryError: { code: "not_in_channel", at: "2026-12-02T15:00:00Z", channelId: "C0123456789" },
    });
    const getSettings = vi
      .fn<SlackSettingsHostAdapter["getSettings"]>()
      .mockResolvedValueOnce({ ok: true, connection: first, connections: [first], linkedUsers: [] })
      .mockResolvedValue({ ok: true, connection: updated, connections: [updated], linkedUsers: [] });
    const adapter: SlackSettingsHostAdapter = {
      getSettings, saveSettings: vi.fn(), testPing: vi.fn(), reconnect: vi.fn(),
      disconnect: vi.fn(), generateLinkCode: vi.fn(), unlinkUser: vi.fn(),
    };

    const { container } = await mount(<SlackSettingsMain adapter={adapter} />);
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Connecting");
    expect(getSettings).toHaveBeenCalledTimes(1);

    const appInput = container.querySelector<HTMLInputElement>('input[type="password"]');
    const typedToken = ["xapp", "poll", "draft"].join("-");
    await act(async () => {
      if (appInput) setInputValue(appInput, typedToken);
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.click();
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SLACK_STATUS_POLL_INTERVAL_MS);
    });
    expect(getSettings).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Error");
    expect(container.querySelector('[data-slack-delivery-error=""]')?.textContent).toContain("C0123456789");
    expect(appInput?.value).toBe(typedToken);
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("true");

    const visSpy = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SLACK_STATUS_POLL_INTERVAL_MS);
    });
    expect(getSettings).toHaveBeenCalledTimes(2);
    visSpy.mockRestore();
  });
});
