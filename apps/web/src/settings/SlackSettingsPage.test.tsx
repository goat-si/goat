// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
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
import { baselineFromConfig } from "./slackSettingsModel.ts";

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

describe("SlackSettingsPage", () => {
  it("exports canonical route path and default policy constants: a new Slack connection runs with Full Access (owner 2026-12-10)", () => {
    expect(SETTINGS_SLACK_PATH).toBe("/settings/slack");
    expect(DEFAULT_SLACK_AUTH_MODE).toBe("linked");
    expect(DEFAULT_SLACK_UNLINKED_RUNTIME_MODE).toBe("full-access");
    expect(baselineFromConfig(null).unlinkedRuntimeModeCeiling).toBe("full-access");
    expect(isValidSlackChannelId("C0123456789")).toBe(true);
    expect(isValidSlackChannelId("G9876543210")).toBe(true);
    expect(isValidSlackChannelId("#general")).toBe(false);
    expect(formatSlackConnectionError(["xoxb", "secret", "leak"].join("-"))).not.toContain("xoxb-");
    expect(formatSlackDeliveryError({ code: "not_in_channel", at: "2026-12-01T00:00:00Z", channelId: "C0123456789" }))
      .toContain("C0123456789");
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

  it("renders connected workspace metadata, openraft lease details, and redacted errors", async () => {
    const config = connectedConfig({
      status: "error",
      lastError: "token_revoked",
      lastDeliveryError: {
        code: "not_in_channel",
        at: "2026-12-01T12:00:00Z",
        channelId: "C0123456789",
      },
    });
    const { container } = await mount(<SlackSettingsPage config={config} />);

    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Error");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T01WORKSPACE");
    expect(container.querySelector('[data-slack-bot-user-id=""]')?.textContent).toContain("U01BOTUSER");

    const leaseEl = container.querySelector('[data-slack-lease-info=""]');
    expect(leaseEl?.textContent).toContain("slack.socket/slack-main");
    expect(leaseEl?.textContent).toContain("mac-studio-01");
    expect(leaseEl?.textContent).toContain("seq 42");
    expect(leaseEl?.textContent).toContain("Lease active");

    const connErr = container.querySelector('[data-slack-connection-error=""]');
    expect(connErr?.getAttribute("role")).toBe("alert");
    expect(connErr?.textContent).toContain("Slack revoked the bot token");

    const deliveryErr = container.querySelector('[data-slack-delivery-error=""]');
    expect(deliveryErr?.getAttribute("role")).toBe("alert");
    expect(deliveryErr?.textContent).toContain("Invite the bot to C0123456789");
  });

  it("switches auth mode to workspace, defaults unlinked ceiling to approval-required, and saves policy", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onSave={onSave} />);

    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    expect(workspaceRadio).not.toBeNull();
    await act(async () => {
      workspaceRadio?.click();
    });

    const ceilingSelect = container.querySelector<HTMLSelectElement>(
      'select[aria-label="Unlinked runtime mode ceiling"]',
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

    // Stored pills shown for all three stored secrets
    expect(container.querySelector('[data-credential-stored="appToken"]')?.textContent).toBe("Stored");
    expect(container.querySelector('[data-credential-stored="botToken"]')?.textContent).toBe("Stored");
    expect(container.querySelector('[data-credential-stored="signingSecret"]')?.textContent).toBe("Stored");

    const inputs = [...container.querySelectorAll<HTMLInputElement>('input[type="password"]')];
    expect(inputs.length).toBe(3);
    for (const input of inputs) {
      expect(input.value).toBe("");
      expect(input.placeholder).toContain("stored");
    }

    // No show/hide button exists when stored inputs are blank (never reveals stored secrets)
    expect(container.querySelector('button[aria-label^="Show typed"]')).toBeNull();

    // Type only a new Bot Token
    const botInput = inputs[1];
    expect(botInput).toBeDefined();
    await act(async () => {
      const newBotToken = ["xoxb", "new", "session", "token"].join("-");
      if (botInput) setInputValue(botInput, newBotToken);
    });

    // Show/hide toggle appears ONLY for the newly typed unsaved token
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
    // After save, typed token is cleared and never remains in the DOM
    expect(botInput?.value).toBe("");
    expect(container.textContent).not.toContain(expectedBotToken);

    // Two-step clear saved credentials: Cancel first, then Confirm clear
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
    const confirmClear = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Confirm clearing saved credentials"]',
    );
    await act(async () => {
      confirmClear?.click();
    });

    expect(onSave).toHaveBeenCalledTimes(2);
    expect(onSave.mock.calls[1]?.[0]).toMatchObject({
      connectionId: "slack-main",
      enabled: false,
      credentials: { clearCredentials: true },
    });
  });

  it("validates token prefixes and prevents connecting without both tokens (setup Step 2)", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={null} onSave={onSave} />);

    // Connect without tokens
    await act(async () => {
      container.querySelector<HTMLButtonElement>("button[data-slack-setup-skip]")?.click();
    });
    const connectBtn = container.querySelector<HTMLButtonElement>("button[data-slack-setup-connect]");
    await act(async () => {
      connectBtn?.click();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Add both an App-Level Token");

    // Enter invalid app token prefix
    const appInput = container.querySelector<HTMLInputElement>('input[data-credential-input="appToken"]');
    await act(async () => {
      if (appInput) setInputValue(appInput, "bad-prefix");
    });
    await act(async () => {
      connectBtn?.click();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector("[data-slack-setup-error]")?.textContent).toContain("xapp-");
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

    // Switch channel scope to listed
    const listedScope = container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]');
    await act(async () => {
      listedScope?.click();
    });

    const allowInput = container.querySelector<HTMLInputElement>('input[aria-label="Add allowed Slack channel ID"]');
    const addChannelBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Add allowed channel"]');

    // Invalid channel rejected
    await act(async () => {
      if (allowInput) setInputValue(allowInput, "#general");
    });
    await act(async () => {
      addChannelBtn?.click();
    });
    expect(container.textContent).toContain("starting with C or G");

    // Add valid channels and remove one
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

    // Expand channel bot bindings disclosure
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

    // Duplicate channel guard
    await act(async () => {
      if (bindChannelInput) setInputValue(bindChannelInput, "C0123456789");
    });
    await act(async () => {
      addBindingBtn?.click();
    });
    expect(container.textContent).toContain("Channel C0123456789 already has a bot binding.");
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");

    // Save and verify payload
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

  it("handles Test ping success/failure, Reconnect, Disconnect, and save error retry", async () => {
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
        config={connectedConfig()}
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
    const failedFeedback = container.querySelector('[data-slack-action-feedback=""]');
    expect(failedFeedback?.getAttribute("role")).toBe("alert");
    expect(failedFeedback?.textContent).toContain("Socket Mode handshake timed out.");

    const reconnectBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Reconnect Slack"]');
    await act(async () => {
      reconnectBtn?.click();
    });
    expect(onReconnect).toHaveBeenCalledWith("slack-main");

    const disconnectBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Disconnect Slack"]');
    await act(async () => {
      disconnectBtn?.click();
    });
    expect(onDisconnect).toHaveBeenCalledWith("slack-main");

    // Trigger dirty state and test save failure then retry
    const toggle = container.querySelector<HTMLButtonElement>('button[role="switch"]');
    await act(async () => {
      toggle?.click();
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

  it("supports freeform bot ID input, removing a bot binding, and resetting unsaved changes", async () => {
    const config = connectedConfig({
      botBindings: [{ channelId: "C01EXISTING1", botId: "bot-alpha" }],
    });
    const { container } = await mount(<SlackSettingsPage config={config} />);

    // Bindings disclosure defaults open when bindings already exist
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    const freeformBotInput = container.querySelector<HTMLInputElement>('input[aria-label="Binding bot ID"]');
    expect(freeformBotInput).not.toBeNull();

    // Remove existing binding -> becomes dirty
    const removeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Remove binding for C01EXISTING1"]');
    await act(async () => {
      removeBtn?.click();
    });
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("0 / 100");
    expect(container.textContent).toContain("You have unsaved changes.");

    // Reset restores saved binding
    const resetBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Reset unsaved Slack changes"]');
    await act(async () => {
      resetBtn?.click();
    });
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    expect(container.textContent).toContain("All changes saved.");
  });

  it("preserves typed tokens and unsaved edits across live status and lease updates (P2-10)", async () => {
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

    // Type half an App-Level Token and switch authMode to workspace without saving
    const appInput = container.querySelector<HTMLInputElement>('input[type="password"]');
    expect(appInput).not.toBeNull();
    await act(async () => {
      if (appInput) setInputValue(appInput, ["xapp", "partial", "half"].join("-"));
    });
    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    await act(async () => {
      workspaceRadio?.click();
    });
    expect(appInput?.value).toBe(["xapp", "partial", "half"].join("-"));
    expect(workspaceRadio?.getAttribute("aria-checked")).toBe("true");

    // Simulate live connecting -> connected status + lease update (editable settings unchanged)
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

    // Live runtime status updated in place
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Connected");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T02LIVEWORK");
    expect(container.querySelector('[data-slack-lease-info=""]')?.textContent).toContain("seq 11");
    expect(container.querySelector('[data-slack-lease-info=""]')?.textContent).toContain("Lease active");

    // Both typed token and unsaved authMode survived intact
    expect(appInput?.value).toBe(["xapp", "partial", "half"].join("-"));
    expect(
      container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked"),
    ).toBe("true");

    // Background settings refresh on same connectionId while dirty also keeps typed token and unsaved draft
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

    // Switching to a different connectionId resets draft and clears typed creds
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
  });

  it("renders account linking panel, generates link code with retry, shows linked users, and unlinks (P2-9)", async () => {
    const onGenerateLinkCode = vi
      .fn<(connectionId: string) => Promise<SlackLinkCodeResult>>()
      .mockRejectedValueOnce(new Error("Control lease temporarily unavailable"))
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

    // Empty state guidance
    const emptyEl = container.querySelector('[data-slack-linked-empty=""]');
    expect(emptyEl?.textContent).toContain(
      "No Slack accounts linked yet. Generate a one-time code and DM the bot link <CODE>.",
    );

    // First generate attempt fails -> inline error with retry
    const genBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Generate Slack link code"]');
    expect(genBtn).not.toBeNull();
    await act(async () => {
      genBtn?.click();
    });
    expect(onGenerateLinkCode).toHaveBeenCalledWith("slack-main");
    const errBox = container.querySelector('[data-slack-link-code-error=""]');
    expect(errBox?.getAttribute("role")).toBe("alert");
    expect(errBox?.textContent).toContain("Control lease temporarily unavailable");

    // Retry succeeds -> displays monospace code, DM instruction, and expiry
    const retryBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Retry generating Slack link code"]');
    await act(async () => {
      retryBtn?.click();
    });
    expect(onGenerateLinkCode).toHaveBeenCalledTimes(2);
    const codeBox = container.querySelector('[data-slack-link-code=""]');
    expect(codeBox?.textContent).toContain("GOAT-7X9K");
    expect(codeBox?.textContent).toContain("link GOAT-7X9K");
    expect(codeBox?.textContent).toContain("2026-12-01T12:15:00Z");

    // Re-render with linked users and unlink one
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
    expect(container.querySelector('[data-linked-slack-user="U01ALICE"]')?.textContent).toContain("Alice");
    expect(container.querySelector('[data-linked-slack-user="U01ALICE"]')?.textContent).toContain("acct-alice");
    expect(container.querySelector('[data-linked-slack-user="U02BOB"]')?.textContent).toContain("U02BOB");

    const unlinkAlice = container.querySelector<HTMLButtonElement>('button[aria-label="Unlink Slack user U01ALICE"]');
    await act(async () => {
      unlinkAlice?.click();
    });
    expect(onUnlinkUser).toHaveBeenCalledWith("slack-main", "U01ALICE");
  });

  it("confirm clear credentials submits saved baseline only without saving unrelated unsaved edits (P3-1)", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={connectedConfig({ authMode: "linked" })} onSave={onSave} />);

    // Change authMode to workspace without saving
    const workspaceRadio = container.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    await act(async () => {
      workspaceRadio?.click();
    });
    expect(workspaceRadio?.getAttribute("aria-checked")).toBe("true");

    // Click Clear saved credentials -> Confirm clear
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

  it("handles host SlackPingReport fields in Test ping feedback (P3-2)", async () => {
    const onTestPing = vi.fn<(id: string) => Promise<SlackPingResult>>().mockResolvedValue({
      ok: true,
      connectionId: "slack-main",
      status: "connected",
      ready: true,
      hasAppToken: true,
      hasBotToken: true,
      leaseSeq: 77,
      message: "Slack Socket Mode ready",
    });
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onTestPing={onTestPing} />);
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Test Slack connection"]')?.click();
    });
    const feedback = container.querySelector('[data-slack-action-feedback=""]');
    expect(feedback?.getAttribute("role")).toBe("status");
    expect(feedback?.textContent).toContain("Slack Socket Mode ready");
    expect(feedback?.textContent).toContain("lease seq 77");
  });

  it("emits zero native title attributes and exposes accessible ARIA attributes", async () => {
    const { container } = await mount(<SlackSettingsPage config={connectedConfig({ hasSigningSecret: true })} />);
    expect(container.querySelectorAll("[title]")).toHaveLength(0);
    expect(container.querySelector('button[role="switch"][aria-label="Enable Slack connection"]')).not.toBeNull();
    expect(container.querySelector('[role="radiogroup"][aria-label="Identity and access policy"]')).not.toBeNull();
    expect(container.querySelector('[role="radiogroup"][aria-label="Slack channel scope"]')).not.toBeNull();
  });
});

function withoutLease(config: SlackConnectionConfig): SlackConnectionConfig {
  const copy = { ...config };
  delete copy.lease;
  return copy;
}

describe("SlackSettingsPage in Korean", () => {
  it("switches the page and its model messages to the ko catalog while mounted", async () => {
    const { container } = await mount(<SlackSettingsPage config={null} />);
    expect(container.textContent).toContain("Set up Slack");
    const configured = await mount(<SlackSettingsPage config={withoutLease(connectedConfig({ enabled: false, status: "disabled" }))} />);
    try {
      await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
      expect(container.textContent).toContain("Slack 설정하기");
      expect(container.textContent).toContain("Slack 앱 만들기");
      expect(configured.container.textContent).toContain("연결 상태");
      expect(configured.container.querySelector("[data-slack-status-label]")?.textContent).toBe("꺼짐");
      expect(container.querySelector('[role="radiogroup"][aria-label="Slack 채널 범위"]')).not.toBeNull();
      expect(container.textContent).toContain("연결된 계정만 (기본값)");
      expect(formatSlackDeliveryError({ code: "not_in_channel", at: "2026-12-01T00:00:00Z", channelId: "C0123456789" }))
        .toBe("봇이 답장을 올릴 수 있도록 C0123456789에 봇을 초대해 주세요.");
    } finally {
      await act(async () => { setWebLocaleForTest(null); });
    }
  });
});

describe("SlackSettingsPage channel list from the host (list_channels)", () => {
  const listed = [
    { id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true },
    { id: "C0RANDOM001", name: "random", isPrivate: false, isMember: true },
  ];
  const settle = async () => {
    for (let i = 0; i < 3; i++) await act(async () => { await Promise.resolve(); });
  };

  it("lists the bot's channels once connected and fills the allowlist picker", async () => {
    const onListChannels = vi.fn(async (_connectionId: string) => ({ kind: "listed" as const, channels: listed }));
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />);
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(1);
    expect(onListChannels).toHaveBeenCalledWith("slack-main");
    expect(container.querySelector("[data-slack-channel-list]")?.getAttribute("data-slack-channel-list")).toBe("listed");
    await act(async () => container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]')?.click());
    const picker = container.querySelector<HTMLElement>('[data-slack-channel-picker="allowlist"]');
    expect(picker?.querySelector('button[data-slack-channel-option="C0ENGCORE01"]')).not.toBeNull();
    // Re-renders (a typed channel ID) never list again; Refresh does.
    setInputValue(container.querySelector<HTMLInputElement>('input[aria-label="Add allowed Slack channel ID"]') as HTMLInputElement, "C0");
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(1);
    const refresh = [...container.querySelectorAll<HTMLButtonElement>("[data-slack-channel-list] button")].find((b) => b.textContent === "Refresh channels");
    await act(async () => refresh?.click());
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-slack-channel-picker="allowlist"]')).not.toBeNull();
  });

  it("forgets the list on disconnect: a reconnect shows Loading, never the list from before", async () => {
    let answer: ((list: { readonly kind: "listed"; readonly channels: typeof listed }) => void) | null = null;
    const onListChannels = vi.fn((_connectionId: string) =>
      onListChannels.mock.calls.length === 1
        ? Promise.resolve({ kind: "listed" as const, channels: listed })
        : new Promise<{ readonly kind: "listed"; readonly channels: typeof listed }>((resolve) => { answer = resolve; }),
    );
    const harness = await mount(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />);
    await settle();
    expect(harness.container.querySelector("[data-slack-channel-list]")?.getAttribute("data-slack-channel-list")).toBe("listed");
    await act(async () => harness.root.render(<SlackSettingsPage config={connectedConfig({ status: "reconnecting" })} onListChannels={onListChannels} />));
    await act(async () => harness.root.render(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />));
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(2);
    expect(harness.container.querySelector("[data-slack-channel-list]")?.getAttribute("data-slack-channel-list")).toBe("loading");
    await act(async () => harness.container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]')?.click());
    expect(harness.container.querySelector("[data-slack-channel-picker]")).toBeNull();
    await act(async () => answer?.({ kind: "listed", channels: listed }));
    await settle();
    expect(harness.container.querySelector('[data-slack-channel-picker="allowlist"]')).not.toBeNull();
  });

  it("does not list channels while Slack is not connected", async () => {
    const onListChannels = vi.fn(async (_connectionId: string) => ({ kind: "listed" as const, channels: listed }));
    const { container } = await mount(<SlackSettingsPage config={connectedConfig({ status: "reconnecting" })} onListChannels={onListChannels} />);
    await settle();
    expect(onListChannels).not.toHaveBeenCalled();
    expect(container.querySelector("[data-slack-channel-list]")).toBeNull();
  });

  it("falls back to manual channel IDs when the host cannot list channels", async () => {
    const onListChannels = vi.fn(async (_connectionId: string) => ({ kind: "unavailable" as const, message: "missing_scope" }));
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />);
    await settle();
    const row = container.querySelector<HTMLElement>("[data-slack-channel-list]");
    expect(row?.getAttribute("data-slack-channel-list")).toBe("failed");
    expect(row?.textContent).toContain("Couldn't list Slack channels. Add channel IDs by hand.");
    expect(row?.textContent).not.toContain("missing_scope");
    await act(async () => container.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]')?.click());
    expect(container.querySelector("[data-slack-channel-picker]")).toBeNull();
    expect(container.querySelector('input[aria-label="Add allowed Slack channel ID"]')).not.toBeNull();
  });
});
