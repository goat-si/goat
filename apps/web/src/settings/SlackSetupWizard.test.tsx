// @vitest-environment jsdom
// Settings > Channels > Slack setup: the 3-step self-hosted wizard, the manifest tools, token auto-detect, the
// configured Setup & Manifest disclosure and the channel picker with its manual fallback.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { slackManifestBundle } from "./slackManifest.ts";
import {
  SlackSettingsPage,
  type SlackConnectionConfig,
  type SlackLinkCodeResult,
  type SlackSettingsSavePayload,
} from "./SlackSettingsPage.tsx";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

const roots: Array<{ root: Root; container: HTMLDivElement }> = [];
async function mount(node: ReactNode) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(node));
  roots.push({ root, container });
  return { container, root };
}

let writeText: ReturnType<typeof vi.fn<(value: string) => Promise<void>>>;
beforeEach(() => {
  writeText = vi.fn<(value: string) => Promise<void>>().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
});
afterEach(async () => {
  for (const { root, container } of roots.splice(0)) {
    await act(async () => root.unmount());
    container.remove();
  }
  vi.restoreAllMocks();
});

function setInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

const tok = (prefix: string) => [prefix, "1111", "2222", "abcdef"].join("-");

type ConfigKey = keyof SlackConnectionConfig;
function configured(overrides: Partial<SlackConnectionConfig> = {}, omit: readonly ConfigKey[] = []): SlackConnectionConfig {
  const config: SlackConnectionConfig = {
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
    ...overrides,
  };
  for (const key of omit) delete (config as Partial<SlackConnectionConfig>)[key];
  return config;
}

const q = <T extends Element = HTMLElement>(root: ParentNode, selector: string) => root.querySelector<T>(selector) as T | null;
const click = async (el: Element | null) => {
  expect(el).not.toBeNull();
  await act(async () => (el as HTMLElement).click());
};

describe("Slack setup wizard (unconfigured)", () => {
  it("shows three steps with Step 1 current and the honest list of steps", async () => {
    const { container } = await mount(<SlackSettingsPage config={null} />);
    const wizard = q(container, "[data-slack-setup-wizard]");
    expect(wizard).not.toBeNull();
    expect(q(container, '[data-slack-setup-step="1"]')?.getAttribute("data-step-state")).toBe("current");
    expect(q(container, '[data-slack-setup-step="2"]')?.getAttribute("data-step-state")).toBe("upcoming");
    expect(q(container, '[data-slack-setup-step="3"]')?.getAttribute("data-step-state")).toBe("upcoming");
    const steps = q(container, "[data-slack-setup-howto]")?.textContent ?? "";
    expect(steps).toContain("Install to Workspace");
    expect(steps).toContain("connections:write");
    expect(steps).toContain("link <CODE>");
    expect(wizard?.textContent).not.toMatch(/60 ?s|seconds|3 clicks/i);
    // While unconfigured the wizard holds the tokens: no second credentials form, status card or save bar.
    expect(q(container, "[data-slack-status-card]")).toBeNull();
    expect(q(container, "[data-slack-save-bar]")).toBeNull();
  });

  it("builds Slack's create link from the chosen preset and app name, with Copy YAML and Copy JSON beside it", async () => {
    const { container } = await mount(<SlackSettingsPage config={null} />);
    const link = q<HTMLAnchorElement>(container, "a[data-slack-create-app]");
    expect(link?.getAttribute("href")).toBe(slackManifestBundle("recommended").createUrl);
    expect(link?.getAttribute("target")).toBe("_blank");
    expect(link?.getAttribute("rel")).toContain("noopener");
    expect(link?.textContent).toContain("Create Slack App");
    expect(q(container, '[data-slack-manifest-preset="recommended"]')?.getAttribute("aria-checked")).toBe("true");

    await click(q(container, '[data-slack-manifest-preset="minimal"]'));
    expect(q(container, "a[data-slack-create-app]")?.getAttribute("href")).toBe(slackManifestBundle("minimal").createUrl);

    const name = q<HTMLInputElement>(container, 'input[aria-label="Slack app name"]');
    await act(async () => setInputValue(name as HTMLInputElement, "Ops Agent"));
    expect(q(container, "a[data-slack-create-app]")?.getAttribute("href")).toBe(slackManifestBundle("minimal", "Ops Agent").createUrl);

    await click(q(container, '[data-slack-copy="yaml"]'));
    expect(writeText).toHaveBeenLastCalledWith(slackManifestBundle("minimal", "Ops Agent").yaml);
    expect(q(container, "[data-slack-copy-feedback]")?.textContent).toContain("Copied");
    await click(q(container, '[data-slack-copy="json"]'));
    expect(writeText).toHaveBeenLastCalledWith(slackManifestBundle("minimal", "Ops Agent").json);

    expect(q(container, "pre[data-slack-manifest-preview]")).toBeNull();
    await click(q(container, "button[data-slack-manifest-preview-toggle]"));
    const preview = q(container, "pre[data-slack-manifest-preview]")?.textContent ?? "";
    expect(preview).toContain("agent_view:");
    expect(preview).not.toContain("assistant_view");
  });

  it("says so when the copy fails instead of claiming it copied", async () => {
    writeText.mockRejectedValueOnce(new Error("denied"));
    const { container } = await mount(<SlackSettingsPage config={null} />);
    await click(q(container, '[data-slack-copy="yaml"]'));
    const feedback = q(container, "[data-slack-copy-feedback]");
    expect(feedback?.getAttribute("role")).toBe("alert");
    expect(feedback?.textContent).not.toContain("Copied");
  });

  it("jumps straight to Step 2 for an existing Slack app", async () => {
    const { container } = await mount(<SlackSettingsPage config={null} />);
    expect(q(container, 'input[data-credential-input="botToken"]')).toBeNull();
    await click(q(container, "button[data-slack-setup-skip]"));
    expect(q(container, '[data-slack-setup-step="2"]')?.getAttribute("data-step-state")).toBe("current");
    expect(q(container, 'input[data-credential-input="botToken"]')).not.toBeNull();
    expect(q(container, 'input[data-credential-input="appToken"]')).not.toBeNull();
    // Signing Secret stays inside Advanced: Socket Mode does not need it.
    expect(q(container, 'input[data-credential-input="signingSecret"]')).toBeNull();
    await click(q(container, "button[data-slack-advanced]"));
    expect(q(container, 'input[data-credential-input="signingSecret"]')).not.toBeNull();
  });

  it("detects a Bot Token pasted into the App-Level field and moves it with one click", async () => {
    const { container } = await mount(<SlackSettingsPage config={null} />);
    await click(q(container, "button[data-slack-setup-next]"));
    const app = q<HTMLInputElement>(container, 'input[data-credential-input="appToken"]') as HTMLInputElement;
    const bot = q<HTMLInputElement>(container, 'input[data-credential-input="botToken"]') as HTMLInputElement;
    await act(async () => setInputValue(app, tok("xoxb")));
    const check = q(container, '[data-slack-token-check="appToken"]');
    expect(check?.textContent).toContain("Bot Token");
    // The notice names the kind, never the value.
    expect(check?.textContent).not.toContain(tok("xoxb"));
    await click(q(container, 'button[data-slack-token-swap="appToken"]'));
    expect(app.value).toBe("");
    expect(bot.value).toBe(tok("xoxb"));
    expect(q(container, '[data-slack-token-check="appToken"]')).toBeNull();
    expect(q(container, "[data-slack-token-moved]")?.textContent).toContain("Bot Token");

    // Crossed tokens swap both ways.
    await act(async () => {
      setInputValue(app, tok("xoxb"));
    });
    await act(async () => setInputValue(bot, tok("xapp")));
    await click(q(container, 'button[data-slack-token-swap="appToken"]'));
    expect(app.value).toBe(tok("xapp"));
    expect(bot.value).toBe(tok("xoxb"));
  });

  it("warns about a user token (xoxp-) and blocks Connect until the right token is there", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={null} onSave={onSave} />);
    await click(q(container, "button[data-slack-setup-skip]"));
    await click(q(container, "button[data-slack-setup-connect]"));
    expect(onSave).not.toHaveBeenCalled();
    expect(q(container, '[data-slack-setup-step="2"] [role="alert"]')?.textContent).toContain("Add both");

    const bot = q<HTMLInputElement>(container, 'input[data-credential-input="botToken"]') as HTMLInputElement;
    await act(async () => setInputValue(bot, tok("xoxp")));
    expect(q(container, '[data-slack-token-check="botToken"]')?.textContent).toContain("user token");
    await click(q(container, "button[data-slack-setup-connect]"));
    expect(onSave).not.toHaveBeenCalled();
  });

  it("connects with both tokens, then verifies identity and Socket Mode and hands out a copyable link command", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const onGenerateLinkCode = vi
      .fn<(id: string) => Promise<SlackLinkCodeResult>>()
      .mockResolvedValue({ code: "GOAT-7X9K", expiresAt: "2026-12-05T12:15:00Z" });
    const { container, root } = await mount(
      <SlackSettingsPage config={null} onSave={onSave} onGenerateLinkCode={onGenerateLinkCode} />,
    );
    await click(q(container, "button[data-slack-setup-skip]"));
    await act(async () => setInputValue(q<HTMLInputElement>(container, 'input[data-credential-input="botToken"]') as HTMLInputElement, tok("xoxb")));
    await act(async () => setInputValue(q<HTMLInputElement>(container, 'input[data-credential-input="appToken"]') as HTMLInputElement, tok("xapp")));
    await click(q(container, "button[data-slack-setup-connect]"));
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave.mock.calls[0]?.[0]).toMatchObject({
      enabled: true,
      authMode: "linked",
      credentials: { appToken: tok("xapp"), botToken: tok("xoxb") },
    });
    expect(container.textContent).not.toContain(tok("xoxb"));

    // The host answers with the connection still connecting: both checks say so honestly.
    const pages = (config: SlackConnectionConfig) => (
      <SlackSettingsPage config={config} onSave={onSave} onGenerateLinkCode={onGenerateLinkCode} />
    );
    await act(async () => root.render(pages(configured({ status: "connecting" }, ["botUserId", "teamId"]))));
    expect(q(container, '[data-slack-setup-step="3"]')?.getAttribute("data-step-state")).toBe("current");
    expect(q(container, '[data-slack-check="identity"]')?.getAttribute("data-check-state")).toBe("pending");
    expect(q(container, '[data-slack-check="socket"]')?.getAttribute("data-check-state")).toBe("pending");

    await act(async () => root.render(pages(configured())));
    expect(q(container, '[data-slack-check="identity"]')?.getAttribute("data-check-state")).toBe("ok");
    expect(q(container, '[data-slack-check="identity"]')?.textContent).toContain("U01BOTUSER");
    expect(q(container, '[data-slack-check="socket"]')?.getAttribute("data-check-state")).toBe("ok");

    await click(q(container, "button[data-slack-setup-generate]"));
    expect(onGenerateLinkCode).toHaveBeenCalledWith("slack-main");
    await click(q(container, "button[data-slack-copy-link-command]"));
    expect(writeText).toHaveBeenLastCalledWith("link GOAT-7X9K");

    await click(q(container, "button[data-slack-setup-finish]"));
    expect(q(container, "[data-slack-setup-wizard]")).toBeNull();
    expect(q(container, "[data-slack-status-card]")).not.toBeNull();
  });

  it("keeps the wizard while only one of the two tokens is stored", async () => {
    const { container } = await mount(
      <SlackSettingsPage config={configured({ status: "error", lastError: "missing_token", hasAppToken: false }, ["botUserId"])} />,
    );
    expect(q(container, "[data-slack-setup-wizard]")).not.toBeNull();
    expect(q(container, '[data-slack-setup-step="2"]')?.getAttribute("data-step-state")).toBe("current");
    expect(q(container, '[data-credential-stored="botToken"]')).not.toBeNull();
  });
});

describe("Slack settings when configured", () => {
  it("keeps the compact status with linked count, and a collapsed Setup & Manifest disclosure with the Agent View note", async () => {
    const { container } = await mount(
      <SlackSettingsPage
        config={configured()}
        linkedUsers={[{ slackUserId: "U01ALICE", goatAccountId: "acct-alice" }]}
      />,
    );
    expect(q(container, "[data-slack-setup-wizard]")).toBeNull();
    expect(q(container, "[data-slack-status-linked-count]")?.textContent).toContain("1 linked");
    const toggle = q(container, "button[data-slack-setup-manifest-disclosure]");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(q(container, "[data-slack-manifest]")).toBeNull();
    await click(toggle);
    expect(q(container, "[data-slack-manifest]")).not.toBeNull();
    expect(q(container, "[data-slack-agent-view-note]")?.textContent).toContain("cannot be undone");
  });
});

describe("Slack channel picker", () => {
  const channels = [
    { id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true },
    { id: "G0SECRET001", name: "eng-secret", isPrivate: true, isMember: false },
    { id: "C0RANDOM001", name: "random", isPrivate: false, isMember: true },
  ];

  it("picks allowed channels by name and shows them as #name", async () => {
    const onSave = vi.fn<(patch: SlackSettingsSavePayload) => Promise<void>>().mockResolvedValue(undefined);
    const { container } = await mount(<SlackSettingsPage config={configured()} availableChannels={channels} onSave={onSave} />);
    await click(q(container, 'button[data-channel-scope="listed"]'));
    const picker = q(container, '[data-slack-channel-picker="allowlist"]') as HTMLElement;
    expect(picker).not.toBeNull();
    await act(async () => setInputValue(q<HTMLInputElement>(picker, 'input[aria-label="Search Slack channels"]') as HTMLInputElement, "#eng"));
    expect(q(picker, 'button[data-slack-channel-option="C0RANDOM001"]')).toBeNull();
    expect(q(picker, 'button[data-slack-channel-option="G0SECRET001"]')?.textContent).toContain("Private");
    expect(q(picker, 'button[data-slack-channel-option="G0SECRET001"]')?.textContent).toContain("invite");
    await click(q(picker, 'button[data-slack-channel-option="C0ENGCORE01"]'));
    expect(q(container, '[data-channel-allowlist] ul')?.textContent).toContain("#eng-core");
    expect(q(picker, 'button[data-slack-channel-option="C0ENGCORE01"]')).toBeNull();
    // Manual IDs still work beside the picker.
    expect(q(container, 'input[aria-label="Add allowed Slack channel ID"]')).not.toBeNull();
    await click(q(container, 'button[aria-label="Save Slack settings"]'));
    expect(onSave.mock.calls[0]?.[0]).toMatchObject({ channelScope: "listed", allowedChannelIds: ["C0ENGCORE01"] });
  });

  it("picks a binding channel from the list", async () => {
    const { container } = await mount(
      <SlackSettingsPage config={configured()} availableChannels={channels} availableBots={[{ id: "bot-ops", name: "Ops Bot" }]} />,
    );
    const expand = [...container.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")].find((b) => b.textContent?.includes("Channel bot bindings"));
    await click(expand ?? null);
    const picker = q(container, '[data-slack-channel-picker="binding"]') as HTMLElement;
    await click(q(picker, 'button[data-slack-channel-option="C0RANDOM001"]'));
    expect(q<HTMLInputElement>(container, 'input[aria-label="Binding channel ID"]')?.value).toBe("C0RANDOM001");
  });

  it("falls back to manual channel IDs when the host lists no channels", async () => {
    const { container } = await mount(<SlackSettingsPage config={configured()} availableChannels={[]} />);
    await click(q(container, 'button[data-channel-scope="listed"]'));
    expect(q(container, "[data-slack-channel-picker]")).toBeNull();
    expect(q(container, 'input[aria-label="Add allowed Slack channel ID"]')).not.toBeNull();
  });
});

