// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SlackSettingsPage, type SlackConnectionConfig } from "./SlackSettingsPage.tsx";
import { SlackToolOptInsPanel } from "./SlackToolOptInsPanel.tsx";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

const roots: { root: Root; container: HTMLDivElement }[] = [];

async function mount(node: ReactNode): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(node));
  roots.push({ root, container });
  return container;
}

afterEach(async () => {
  for (const { root, container } of roots.splice(0)) {
    await act(async () => root.unmount());
    container.remove();
  }
});

function config(overrides: Partial<SlackConnectionConfig> = {}): SlackConnectionConfig {
  return {
    connectionId: "slack-main", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false,
    teamId: "T01WORKSPACE", botUserId: "U01BOTUSER", authMode: "linked", unlinkedRuntimeModeCeiling: "full-access",
    channelScope: "all", allowedChannelIds: [], botBindings: [], status: "connected", ...overrides,
  };
}

const toggle = (c: HTMLElement, name: string) => c.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label="${name}"]`);
const button = (c: HTMLElement, label: string) =>
  [...c.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label || b.getAttribute("aria-label") === label);

function type(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function click(el: HTMLElement | null | undefined) {
  expect(el).toBeTruthy();
  await act(async () => el?.click());
}

describe("SlackToolOptInsPanel", () => {
  it("reads every tool as off on a host that sends no opt-ins and offers nothing to save", async () => {
    const c = await mount(<SlackToolOptInsPanel config={config()} channels={[]} idPrefix="t" onSaveToolOptIns={vi.fn()} />);
    for (const name of ["Member lookup", "Channel history", "Search"]) {
      expect(toggle(c, name)?.getAttribute("aria-checked")).toBe("false");
    }
    expect(c.querySelector("[data-slack-history-channels]")).toBeNull();
    expect(c.querySelector("[data-slack-search-token]")).toBeNull();
    expect(button(c, "Save Slack agent tools")?.disabled).toBe(true);
  });

  it("saves member lookup and allowlisted channel history, refusing a bad channel id", async () => {
    const onSave = vi.fn(async () => {});
    const c = await mount(<SlackToolOptInsPanel config={config()} channels={[]} idPrefix="t" onSaveToolOptIns={onSave} />);
    await click(toggle(c, "Member lookup"));
    await click(toggle(c, "Channel history"));
    expect(c.querySelector("[data-slack-history-channels] [role=note]")?.textContent).toContain("at least one channel");
    const input = c.querySelector<HTMLInputElement>('input[aria-label="Add a channel ID for history"]');
    expect(input).toBeTruthy();
    if (input === null) return;
    await act(async () => type(input, "#general"));
    await click(button(c, "Add"));
    expect(c.textContent).toContain("starts with C or G");
    await act(async () => type(input, "c0123456789"));
    await click(button(c, "Add"));
    expect(c.querySelector('[data-slack-history-channel="C0123456789"]')).toBeTruthy();
    await click(button(c, "Save Slack agent tools"));
    expect(onSave).toHaveBeenCalledWith("slack-main", {
      members: true, history: true, historyChannelIds: ["C0123456789"], search: false,
    });
    expect(c.querySelector("[role=status]")?.textContent).toBe("Agent tools saved.");
  });

  it("takes only a user token for search and removes a saved one", async () => {
    const onToken = vi.fn(async () => {});
    const saved = config({ hasUserToken: true, toolOptIns: { members: false, history: false, historyChannelIds: [], search: true } });
    const c = await mount(<SlackToolOptInsPanel config={saved} channels={[]} idPrefix="t" onSaveUserToken={onToken} />);
    expect(c.querySelector("[data-slack-search-token] [role=note]")?.textContent).toContain("is saved");
    const input = c.querySelector<HTMLInputElement>('input[aria-label="User token (xoxp-)"]');
    expect(input?.type).toBe("password");
    if (input === null) return;
    await act(async () => type(input, ["xoxb", "1", "2", "bot"].join("-")));
    expect(button(c, "Save token")?.disabled).toBe(true);
    expect(c.textContent).toContain("starts with xoxp-");
    const userToken = ["xoxp", "1", "2", "user"].join("-");
    await act(async () => type(input, userToken));
    await click(button(c, "Save token"));
    expect(onToken).toHaveBeenLastCalledWith("slack-main", userToken);
    await click(button(c, "Remove token"));
    expect(onToken).toHaveBeenLastCalledWith("slack-main", null);
  });

  it("keeps the manifest's create link in sync with the tools turned on", async () => {
    const c = await mount(<SlackToolOptInsPanel config={config()} channels={[]} idPrefix="t" />);
    await click(c.querySelector<HTMLButtonElement>("[data-slack-tools-manifest-toggle]"));
    const href = () => c.querySelector<HTMLAnchorElement>("[data-slack-create-app]")?.href ?? "";
    expect(decodeURIComponent(href())).not.toContain("users:read");
    await click(toggle(c, "Member lookup"));
    await click(toggle(c, "Search"));
    expect(decodeURIComponent(href())).toContain('"users:read.email"');
    expect(decodeURIComponent(href())).toContain('user:\n      - "search:read"');
  });

  it("appears on the Slack page once Slack is set up, never before", async () => {
    const set = await mount(<SlackSettingsPage config={config()} />);
    expect(set.querySelector("[data-slack-tool-opt-ins]")).toBeTruthy();
    const unset = await mount(<SlackSettingsPage config={null} />);
    expect(unset.querySelector("[data-slack-tool-opt-ins]")).toBeNull();
  });
});
