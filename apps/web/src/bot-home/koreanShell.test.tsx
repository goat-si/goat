// @vitest-environment jsdom
// #5620: in a Korean app the desktop shell still read English: back/forward, attach and send labels, and the main
// bot's default purpose "Your main bot" (written by the host, crates/goat2-host-core/src/bot/registry.rs). These render
// the shell pieces in Korean and fail on any of those English strings.
import * as fs from "node:fs";
import * as path from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({ LegendList: () => null }));

import { goatBotPaletteItems } from "../components/goatBot/goatBotPaletteItems.tsx";
import { ComposerAttachButton } from "../components/chat/ComposerAttachAction.tsx";
import { HistoryNavigationButtons } from "../components/sidebar/HistoryNavigationButtons.tsx";
import { followUpSendButtonLabels } from "../host/followUpMode.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { BotEmptyState } from "./BotEmptyState.tsx";
import { botRow, connectedClient, makeBotCard, mountWithHost } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
beforeEach(() => {
  setWebLocaleForTest("ko");
  // jsdom has no Navigation API; the history buttons read canGoBack/canGoForward from it.
  Object.defineProperty(window, "navigation", {
    configurable: true,
    value: { canGoBack: true, canGoForward: false, addEventListener() {}, removeEventListener() {} },
  });
});
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function mount(node: ReactNode): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

const labels = (host: HTMLElement) => [...host.querySelectorAll("button")].map((b) => b.getAttribute("aria-label"));

describe("Korean desktop shell (#5620)", () => {
  it("names back, forward and attach in Korean", () => {
    expect(labels(mount(<HistoryNavigationButtons />))).toEqual([ko["nav.history.back"], ko["nav.history.forward"]]);
    expect(labels(mount(<ComposerAttachButton onOpenPicker={() => {}} />))).toEqual([ko["composer.attachFiles"]]);
    expect(ko["nav.history.back"]).not.toBe("Go back");
  });

  it("labels the send button in Korean in every follow-up state", () => {
    const base = { editing: false, running: true, card: { followUpMode: "followup" as const }, macPlatform: true, locale: "ko" as const };
    expect(followUpSendButtonLabels({ ...base, editing: true, followUpBehavior: "steer" })).toEqual({ ariaLabel: ko["composer.send.saveQueued"] });
    expect(followUpSendButtonLabels({ ...base, running: false, followUpBehavior: "steer" })).toEqual({ ariaLabel: ko["composer.send.label"] });
    expect(followUpSendButtonLabels({ ...base, followUpBehavior: "steer" })).toEqual({
      ariaLabel: ko["composer.send.steer"],
      title: ko["composer.send.clickSteer"].replace("{modifier}", "⌘"),
    });
    expect(followUpSendButtonLabels({ ...base, macPlatform: false, followUpBehavior: "queue" })).toEqual({
      ariaLabel: ko["composer.send.queue"],
      title: ko["composer.send.clickQueue"].replace("{modifier}", "Ctrl"),
    });
  });

  it("shows the host's default main bot purpose in Korean and a purpose the person wrote as written", () => {
    const card = makeBotCard("thread-main");
    const { client } = connectedClient(card);
    const main = mountWithHost(client, <BotEmptyState bot={{ ...botRow(card), purpose: "Your main bot" }} onPickPrompt={() => {}} />);
    cleanups.push(() => { main.unmount(); client.close(); });
    const subtitle = main.host.querySelector(".bot-empty-subtitle")?.textContent;
    expect(subtitle).toBe(ko["botHome.mainBotPurpose"]);
    expect(main.host.textContent).not.toContain("Your main bot");

    const typed = mountWithHost(client, <BotEmptyState bot={{ ...botRow(card), purpose: "Release notes and triage" }} onPickPrompt={() => {}} />);
    cleanups.push(() => typed.unmount());
    expect(typed.host.querySelector(".bot-empty-subtitle")?.textContent).toBe("Release notes and triage");
  });

  it("describes bots in the command palette in Korean and still finds the main bot by its stored purpose", () => {
    const face = { shape: "goat", color: "#0169CC", goat: false };
    const { actions, search } = goatBotPaletteItems(
      [
        { botId: "goat", name: "GOAT", purpose: "Your main bot", role: "main", face },
        { botId: "helper", name: "Helper", purpose: "", role: "member", face },
      ] as never,
      null,
    );
    expect(actions[0]?.description).toBe(ko["botHome.mainBotPurpose"]);
    expect(actions[0]?.searchTerms).toContain("Your main bot");
    expect(search[0]?.description).toBe(ko["botSidebar.roleMember"]);
  });

  it("keeps the sentinel in step with the host's default purpose", () => {
    const registry = fs.readFileSync(path.resolve(import.meta.dirname, "../../../../crates/goat2-host-core/src/bot/registry.rs"), "utf8");
    expect(registry).toContain('"Your main bot".to_owned()');
  });
});
