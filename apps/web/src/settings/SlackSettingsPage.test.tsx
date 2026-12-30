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

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

interface Harness {
  readonly container: HTMLDivElement;
  readonly root: Root;
  readonly rerender: (node: ReactNode) => Promise<void>;
  readonly cleanup: () => Promise<void>;
}

const activeHarnesses: Harness[] = [];

async function mount(node: ReactNode): Promise<Harness> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const rerender = (next: ReactNode) => act(async () => { root.render(next); });
  await rerender(node);
  const harness: Harness = {
    container,
    root,
    rerender,
    cleanup: async () => { await act(async () => { root.unmount(); }); container.remove(); },
  };
  activeHarnesses.push(harness);
  return harness;
}

afterEach(async () => {
  while (activeHarnesses.length > 0) await activeHarnesses.pop()?.cleanup();
  vi.restoreAllMocks();
});

const click = (el: Element | null | undefined) => act(async () => { (el as HTMLElement | null | undefined)?.click(); });
const clickSel = (root: ParentNode, sel: string) => click(root.querySelector(sel));
const clickAria = (root: ParentNode, label: string) => clickSel(root, `button[aria-label="${label}"]`);

function setInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

function setSelectValue(select: HTMLSelectElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(select, value);
  select.dispatchEvent(new Event("change", { bubbles: true }));
}

const typeIn = (input: HTMLInputElement | null | undefined, value: string) =>
  act(async () => { if (input) setInputValue(input, value); });
const selectIn = (select: HTMLSelectElement | null | undefined, value: string) =>
  act(async () => { if (select) setSelectValue(select, value); });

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
    expect(loadingEl?.getAttribute("role")).toBe("status");
    expect(loadingEl?.getAttribute("aria-busy")).toBe("true");
    await loadingView.cleanup();

    const onRetryLoad = vi.fn();
    const errorView = await mount(
      <SlackSettingsPage config={null} loadError="Host did not respond within 5 seconds." onRetryLoad={onRetryLoad} />,
    );
    const errorBox = errorView.container.querySelector('[data-slack-load-error=""]');
    expect(errorBox?.getAttribute("role")).toBe("alert");
    expect(errorBox?.textContent).toContain("Host did not respond within 5 seconds.");
    const retryBtn = errorView.container.querySelector<HTMLButtonElement>('button[aria-label="Retry loading Slack settings"]');
    expect(retryBtn).not.toBeNull();
    await click(retryBtn);
    expect(onRetryLoad).toHaveBeenCalledTimes(1);
  });

  it("renders unconfigured empty state defaulting to linked auth mode and guides setup", async () => {
    const { container } = await mount(<SlackSettingsMain />);
    expect(container.querySelector('[data-slack-empty-onboarding=""]')?.textContent).toContain("App-Level Token (xapp-)");
    expect(container.querySelector('button[data-auth-mode="linked"]')?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector('[data-unlinked-ceiling-panel=""]')).toBeNull();
  });

  it("renders connected workspace metadata, openraft lease details, and redacted errors", async () => {
    const config = connectedConfig({
      status: "error",
      lastError: "token_revoked",
      lastDeliveryError: { code: "not_in_channel", at: "2026-12-01T12:00:00Z", channelId: "C0123456789" },
    });
    const { container } = await mount(<SlackSettingsPage config={config} />);

    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Error");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T01WORKSPACE");
    expect(container.querySelector('[data-slack-bot-user-id=""]')?.textContent).toContain("U01BOTUSER");

    const leaseEl = container.querySelector('[data-slack-lease-info=""]');
    for (const part of ["slack.socket/slack-main", "mac-studio-01", "seq 42", "Lease active"]) {
      expect(leaseEl?.textContent).toContain(part);
    }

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
    await click(workspaceRadio);

    const ceilingSelect = container.querySelector<HTMLSelectElement>('select[aria-label="Unlinked runtime mode ceiling"]');
    expect(ceilingSelect?.value).toBe("approval-required");
    await selectIn(ceilingSelect, "auto-accept-edits");
    await clickAria(container, "Save Slack settings");

    expect(onSave).toHaveBeenCalledTimes(1);
    const payload = onSave.mock.calls[0]?.[0];
    expect(payload).toEqual({
      connectionId: "slack-main", enabled: true, authMode: "workspace",
      unlinkedRuntimeModeCeiling: "auto-accept-edits", channelScope: "all", allowedChannelIds: [], botBindings: [],
    });
    expect(payload?.credentials).toBeUndefined();
    expect(container.querySelector('[data-slack-save-status=""]')?.textContent).toContain("Slack settings saved.");
  });

  it("enforces write-only masked credentials, omits blank fields, allows typed-only reveal, and supports two-step clear", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(
      <SlackSettingsPage config={connectedConfig({ hasAppToken: true, hasBotToken: true, hasSigningSecret: true })} onSave={onSave} />,
    );

    for (const key of ["appToken", "botToken", "signingSecret"]) {
      expect(container.querySelector(`[data-credential-stored="${key}"]`)?.textContent).toBe("Stored");
    }
    const inputs = [...container.querySelectorAll<HTMLInputElement>('input[type="password"]')];
    expect(inputs).toHaveLength(3);
    for (const input of inputs) {
      expect(input.value).toBe("");
      expect(input.placeholder).toContain("stored");
    }
    expect(container.querySelector('button[aria-label^="Show typed"]')).toBeNull();

    const newBotToken = ["xoxb", "new", "session", "token"].join("-");
    const botInput = inputs[1];
    expect(botInput).toBeDefined();
    await typeIn(botInput, newBotToken);

    const showBotBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Show typed Bot User OAuth Token"]');
    expect(showBotBtn).not.toBeNull();
    await click(showBotBtn);
    expect(botInput?.type).toBe("text");

    await clickAria(container, "Save Slack settings");
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]?.credentials).toEqual({ botToken: newBotToken });
    expect(botInput?.value).toBe("");
    expect(container.textContent).not.toContain(newBotToken);

    // Two-step clear saved credentials: Cancel first, then Confirm clear
    await clickAria(container, "Clear saved credentials");
    expect(container.querySelector('[data-clear-credentials-confirm=""]')).not.toBeNull();
    await clickAria(container, "Cancel clearing saved credentials");
    expect(container.querySelector('[data-clear-credentials-confirm=""]')).toBeNull();
    expect(onSave).toHaveBeenCalledTimes(1);

    await clickAria(container, "Clear saved credentials");
    await clickAria(container, "Confirm clearing saved credentials");
    expect(onSave).toHaveBeenCalledTimes(2);
    expect(onSave.mock.calls[1]?.[0]).toMatchObject({
      connectionId: "slack-main", enabled: false, credentials: { clearCredentials: true },
    });
  });

  it("validates token prefixes and prevents connecting without both tokens (setup Step 2)", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={null} onSave={onSave} />);

    await clickSel(container, "button[data-slack-setup-skip]");
    const connectBtn = container.querySelector<HTMLButtonElement>("button[data-slack-setup-connect]");
    await click(connectBtn);
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Add both an App-Level Token");

    await typeIn(container.querySelector<HTMLInputElement>('input[data-credential-input="appToken"]'), "bad-prefix");
    await click(connectBtn);
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector("[data-slack-setup-error]")?.textContent).toContain("xapp-");
  });

  it("manages channel allowlist and channel-to-bot bindings with validation and duplicate guard", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(
      <SlackSettingsPage
        config={connectedConfig()}
        availableBots={[{ id: "bot-ops", name: "Ops Bot" }, { id: "bot-review", name: "Review Bot" }]}
        onSave={onSave}
      />,
    );

    await clickSel(container, 'button[data-channel-scope="listed"]');
    const allowInput = container.querySelector<HTMLInputElement>('input[aria-label="Add allowed Slack channel ID"]');
    const addChannelBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Add allowed channel"]');

    await typeIn(allowInput, "#general");
    await click(addChannelBtn);
    expect(container.textContent).toContain("starting with C or G");

    await typeIn(allowInput, "c0123456789, G9988776655");
    await click(addChannelBtn);
    expect(container.textContent).toContain("C0123456789");
    expect(container.textContent).toContain("G9988776655");

    await clickAria(container, "Remove channel G9988776655");
    expect(container.textContent).not.toContain("G9988776655");

    const expandBindings = [...container.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")].find((btn) =>
      btn.textContent?.includes("Channel bot bindings"),
    );
    expect(expandBindings?.getAttribute("aria-expanded")).toBe("false");
    await click(expandBindings);
    expect(expandBindings?.getAttribute("aria-expanded")).toBe("true");

    const bindChannelInput = container.querySelector<HTMLInputElement>('input[aria-label="Binding channel ID"]');
    const bindBotSelect = container.querySelector<HTMLSelectElement>('select[aria-label="Binding bot"]');
    const addBindingBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Add channel bot binding"]');

    await act(async () => {
      if (bindChannelInput) setInputValue(bindChannelInput, "C0123456789");
      if (bindBotSelect) setSelectValue(bindBotSelect, "bot-review");
    });
    await click(addBindingBtn);
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    expect(container.textContent).toContain("Review Bot (bot-review)");

    // Duplicate channel guard
    await typeIn(bindChannelInput, "C0123456789");
    await click(addBindingBtn);
    expect(container.textContent).toContain("Channel C0123456789 already has a bot binding.");
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");

    await clickAria(container, "Save Slack settings");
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
      <SlackSettingsPage config={connectedConfig()} onSave={onSave} onTestPing={onTestPing} onReconnect={onReconnect} onDisconnect={onDisconnect} />,
    );

    const pingBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Test Slack connection"]');
    await click(pingBtn);
    expect(onTestPing).toHaveBeenCalledWith("slack-main");
    const feedback = () => container.querySelector('[data-slack-action-feedback=""]');
    expect(feedback()?.getAttribute("role")).toBe("status");
    expect(feedback()?.textContent).toContain("Connected in 38 ms");
    expect(feedback()?.textContent).toContain("CoreOps");

    await click(pingBtn);
    expect(feedback()?.getAttribute("role")).toBe("alert");
    expect(feedback()?.textContent).toContain("Socket Mode handshake timed out.");

    await clickAria(container, "Reconnect Slack");
    expect(onReconnect).toHaveBeenCalledWith("slack-main");
    await clickAria(container, "Disconnect Slack");
    expect(onDisconnect).toHaveBeenCalledWith("slack-main");

    await clickSel(container, 'button[role="switch"]');
    await clickAria(container, "Save Slack settings");
    expect(container.textContent).toContain("Host disk full");

    await clickAria(container, "Save Slack settings");
    expect(onSave).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-slack-save-status=""]')?.textContent).toContain("Slack settings saved.");
  });

  it("supports freeform bot ID input, removing a bot binding, and resetting unsaved changes", async () => {
    const { container } = await mount(
      <SlackSettingsPage config={connectedConfig({ botBindings: [{ channelId: "C01EXISTING1", botId: "bot-alpha" }] })} />,
    );

    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    expect(container.querySelector('input[aria-label="Binding bot ID"]')).not.toBeNull();

    await clickAria(container, "Remove binding for C01EXISTING1");
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("0 / 100");
    expect(container.textContent).toContain("You have unsaved changes.");

    await clickAria(container, "Reset unsaved Slack changes");
    expect(container.querySelector('[data-binding-count=""]')?.textContent).toBe("1 / 100");
    expect(container.textContent).toContain("All changes saved.");
  });

  it("preserves typed tokens and unsaved edits across live status and lease updates", async () => {
    const partial = ["xapp", "partial", "half"].join("-");
    const initial = connectedConfig({
      status: "connecting",
      lease: { connectionId: "slack-main", leaseKey: "slack.socket/slack-main", holderMachineId: "mac-studio-01", leaseSeq: 10, active: false },
    });
    const { container, rerender } = await mount(<SlackSettingsPage config={initial} />);

    const appInput = container.querySelector<HTMLInputElement>('input[type="password"]');
    expect(appInput).not.toBeNull();
    await typeIn(appInput, partial);
    await clickSel(container, 'button[data-auth-mode="workspace"]');
    expect(appInput?.value).toBe(partial);
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("true");

    // Live connecting -> connected status + lease update preserves draft & typed token
    const liveUpdated = connectedConfig({
      status: "connected", teamId: "T02LIVEWORK", botUserId: "U02LIVEBOT",
      lease: { connectionId: "slack-main", leaseKey: "slack.socket/slack-main", holderMachineId: "mac-studio-01", leaseSeq: 11, active: true },
    });
    await rerender(<SlackSettingsPage config={liveUpdated} />);
    expect(container.querySelector('[data-slack-status-label=""]')?.textContent).toBe("Connected");
    expect(container.querySelector('[data-slack-team-id=""]')?.textContent).toContain("T02LIVEWORK");
    expect(container.querySelector('[data-slack-lease-info=""]')?.textContent).toContain("seq 11");
    expect(container.querySelector('[data-slack-lease-info=""]')?.textContent).toContain("Lease active");
    expect(appInput?.value).toBe(partial);
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("true");

    // Background settings refresh on same connectionId while dirty also preserves draft
    await rerender(<SlackSettingsPage config={connectedConfig({ ...liveUpdated, channelScope: "listed", allowedChannelIds: ["C0999999999"] })} />);
    expect(appInput?.value).toBe(partial);
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("true");

    // Switching connectionId resets draft and clears typed creds
    await rerender(<SlackSettingsPage config={connectedConfig({ connectionId: "slack-secondary", authMode: "linked" })} />);
    expect(appInput?.value).toBe("");
    expect(container.querySelector('button[data-auth-mode="linked"]')?.getAttribute("aria-checked")).toBe("true");
  });

  it("renders account linking panel, generates link code with retry, shows linked users, and unlinks", async () => {
    const onGenerateLinkCode = vi
      .fn<(connectionId: string) => Promise<SlackLinkCodeResult>>()
      .mockRejectedValueOnce(new Error("Control lease temporarily unavailable"))
      .mockResolvedValueOnce({ code: "GOAT-7X9K", expiresAt: "2026-12-01T12:15:00Z" });
    const onUnlinkUser = vi.fn<(connectionId: string, slackUserId: string) => Promise<void>>().mockResolvedValue(undefined);

    const { container, rerender } = await mount(
      <SlackSettingsPage config={connectedConfig()} linkedUsers={[]} onGenerateLinkCode={onGenerateLinkCode} onUnlinkUser={onUnlinkUser} />,
    );

    expect(container.querySelector('[data-slack-linked-empty=""]')?.textContent).toContain(
      "No Slack accounts linked yet. Generate a one-time code and DM the bot link <CODE>.",
    );

    const genBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Generate Slack link code"]');
    expect(genBtn).not.toBeNull();
    await click(genBtn);
    expect(onGenerateLinkCode).toHaveBeenCalledWith("slack-main");
    const errBox = container.querySelector('[data-slack-link-code-error=""]');
    expect(errBox?.getAttribute("role")).toBe("alert");
    expect(errBox?.textContent).toContain("Control lease temporarily unavailable");

    await clickAria(container, "Retry generating Slack link code");
    expect(onGenerateLinkCode).toHaveBeenCalledTimes(2);
    const codeBox = container.querySelector('[data-slack-link-code=""]');
    for (const part of ["GOAT-7X9K", "link GOAT-7X9K", "2026-12-01T12:15:00Z"]) expect(codeBox?.textContent).toContain(part);

    const users: SlackLinkedUser[] = [
      { slackUserId: "U01ALICE", displayName: "Alice", goatAccountId: "acct-alice", linkedAt: "2026-12-01" },
      { slackUserId: "U02BOB", goatAccountId: "acct-bob" },
    ];
    await rerender(
      <SlackSettingsPage config={connectedConfig()} linkedUsers={users} onGenerateLinkCode={onGenerateLinkCode} onUnlinkUser={onUnlinkUser} />,
    );

    expect(container.querySelector('[data-slack-linked-count=""]')?.textContent).toBe("2 linked");
    expect(container.querySelector('[data-linked-slack-user="U01ALICE"]')?.textContent).toContain("Alice");
    expect(container.querySelector('[data-linked-slack-user="U01ALICE"]')?.textContent).toContain("acct-alice");
    expect(container.querySelector('[data-linked-slack-user="U02BOB"]')?.textContent).toContain("U02BOB");

    await clickAria(container, "Unlink Slack user U01ALICE");
    expect(onUnlinkUser).toHaveBeenCalledWith("slack-main", "U01ALICE");
  });

  it("confirm clear credentials submits saved baseline only without saving unrelated unsaved edits", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={connectedConfig({ authMode: "linked" })} onSave={onSave} />);

    await clickSel(container, 'button[data-auth-mode="workspace"]');
    expect(container.querySelector('button[data-auth-mode="workspace"]')?.getAttribute("aria-checked")).toBe("true");
    await clickAria(container, "Clear saved credentials");
    await clickAria(container, "Confirm clearing saved credentials");

    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]).toEqual({
      connectionId: "slack-main", enabled: false, authMode: "linked", unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all", allowedChannelIds: [], botBindings: [], credentials: { clearCredentials: true },
    });
  });

  it("handles host SlackPingReport fields in Test ping feedback", async () => {
    const onTestPing = vi.fn<(id: string) => Promise<SlackPingResult>>().mockResolvedValue({
      ok: true, connectionId: "slack-main", status: "connected", ready: true,
      hasAppToken: true, hasBotToken: true, leaseSeq: 77, message: "Slack Socket Mode ready",
    });
    const { container } = await mount(<SlackSettingsPage config={connectedConfig()} onTestPing={onTestPing} />);
    await clickAria(container, "Test Slack connection");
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
      for (const text of ["Slack 설정하기", "Slack 앱 만들기", "연결된 계정만 (기본값)"]) expect(container.textContent).toContain(text);
      expect(configured.container.textContent).toContain("연결 상태");
      expect(configured.container.querySelector("[data-slack-status-label]")?.textContent).toBe("꺼짐");
      expect(container.querySelector('[role="radiogroup"][aria-label="Slack 채널 범위"]')).not.toBeNull();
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
    await clickSel(container, 'button[data-channel-scope="listed"]');
    expect(container.querySelector('[data-slack-channel-picker="allowlist"] button[data-slack-channel-option="C0ENGCORE01"]')).not.toBeNull();

    setInputValue(container.querySelector<HTMLInputElement>('input[aria-label="Add allowed Slack channel ID"]') as HTMLInputElement, "C0");
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(1);
    const refresh = [...container.querySelectorAll<HTMLButtonElement>("[data-slack-channel-list] button")].find((b) => b.textContent === "Refresh channels");
    await click(refresh);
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
    const { container, rerender } = await mount(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />);
    await settle();
    expect(container.querySelector("[data-slack-channel-list]")?.getAttribute("data-slack-channel-list")).toBe("listed");
    await rerender(<SlackSettingsPage config={connectedConfig({ status: "reconnecting" })} onListChannels={onListChannels} />);
    await rerender(<SlackSettingsPage config={connectedConfig()} onListChannels={onListChannels} />);
    await settle();
    expect(onListChannels).toHaveBeenCalledTimes(2);
    expect(container.querySelector("[data-slack-channel-list]")?.getAttribute("data-slack-channel-list")).toBe("loading");
    await clickSel(container, 'button[data-channel-scope="listed"]');
    expect(container.querySelector("[data-slack-channel-picker]")).toBeNull();
    await act(async () => answer?.({ kind: "listed", channels: listed }));
    await settle();
    expect(container.querySelector('[data-slack-channel-picker="allowlist"]')).not.toBeNull();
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
    await clickSel(container, 'button[data-channel-scope="listed"]');
    expect(container.querySelector("[data-slack-channel-picker]")).toBeNull();
    expect(container.querySelector('input[aria-label="Add allowed Slack channel ID"]')).not.toBeNull();
  });
});
