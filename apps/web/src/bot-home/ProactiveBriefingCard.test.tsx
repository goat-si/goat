// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_PROACTIVE_BOT_SETTINGS, sha256HexUtf8 } from "@goat2/client";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProactiveBriefingCard } from "./ProactiveBriefingCard.tsx";
import { ProactiveInspectorSection } from "../slot-features/bot-inspector/ProactiveInspectorSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const FIXED_NOW = new Date("2026-12-12T08:30:00.000Z");

async function flush(times = 6) {
  await act(async () => {
    for (let i = 0; i < times; i++) {
      // discipline-allow: test-fixed-sleep 0ms macrotask turn flush for FakeHost + React act()
      await new Promise((r) => setTimeout(r, 0));
    }
  });
}

function setTextareaValue(el: HTMLTextAreaElement, value: string) {
  Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountCard(seedProactive = true) {
  const fake = new FakeHost(demoWorld(), {
    connect: "open",
    latency: 0,
    now: () => FIXED_NOW.toISOString(),
  });
  if (seedProactive) {
    fake.enableProactiveScene();
  }
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const onOpenThread = vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => FIXED_NOW, desktop: false, build: null }}>
        <ProactiveBriefingCard onOpenThread={onOpenThread} />
        <ProactiveInspectorSection />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { fake, client, host, onOpenThread };
}

beforeEach(() => {
  setWebLocaleForTest("en");
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) =>
    // discipline-allow: test-fixed-sleep 0ms jsdom requestAnimationFrame polyfill
    setTimeout(() => cb(FIXED_NOW.getTime()), 0)) as unknown as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = ((id: number) =>
    clearTimeout(id)) as unknown as typeof cancelAnimationFrame;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  setWebLocaleForTest(null);
});

describe("ProactiveBriefingCard, ProactiveDraftModal, and ProactiveInspectorSection", () => {
  it("stays collapsed when proactive is disabled and no briefings exist", async () => {
    const { client, host } = mountCard(false);
    await flush();
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...DEFAULT_PROACTIVE_BOT_SETTINGS, enabled: false } });
    });
    await flush();
    expect(host.querySelector("[data-proactive-briefing-card]")).toBeNull();
    expect(host.querySelector('[data-inspector-section="proactive"]')).toBeNull();
  });

  it("renders unread briefing items, provenance drawer, open thread/PR, snooze, mute, and dismiss", async () => {
    const { fake, host, onOpenThread } = mountCard(true);
    await flush();

    const card = host.querySelector<HTMLElement>("[data-proactive-briefing-card]");
    expect(card).not.toBeNull();
    expect(card?.querySelector("[data-proactive-unread-dot]")).not.toBeNull();
    expect(card?.textContent).toContain("Morning Briefing");
    expect(card?.textContent).toContain("PR #4812 checks failed on host-ws");
    expect(card?.textContent).toContain("Billing webhook retry thread needs input");
    expect(card?.textContent).toContain("Staging freeze confirmation in #eng-releases");

    // Provenance drawer expands
    expect(card?.querySelector("[data-proactive-provenance]")).toBeNull();
    const whyBtn = card?.querySelector<HTMLButtonElement>("[data-proactive-why-toggle]");
    act(() => {
      whyBtn?.click();
    });
    const prov = card?.querySelector<HTMLElement>("[data-proactive-provenance]");
    expect(prov).not.toBeNull();
    expect(prov?.textContent).toContain("schedule");
    expect(prov?.textContent).toContain("420");

    // Open PR external link
    const prLink = card?.querySelector<HTMLAnchorElement>("[data-proactive-open-pr]");
    expect(prLink?.getAttribute("href")).toBe("https://github.com/goat-si/goat/pull/4812");

    // Open thread navigates via callback
    const threadBtn = card?.querySelector<HTMLButtonElement>("[data-proactive-open-thread]");
    act(() => {
      threadBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledTimes(1);

    // Snooze 1h on first item
    const snoozeToggle = card?.querySelector<HTMLButtonElement>("[data-proactive-snooze-toggle]");
    act(() => {
      snoozeToggle?.click();
    });
    const snooze1h = card?.querySelector<HTMLButtonElement>('[data-proactive-snooze-preset="1h"]');
    act(() => {
      snooze1h?.click();
    });
    await flush();
    expect(
      fake.received.some(
        (f) => f.type === "proactive_action" && f.action.action === "snooze_item",
      ),
    ).toBe(true);

    // Mute next item
    const muteBtn = card?.querySelector<HTMLButtonElement>("[data-proactive-mute]");
    act(() => {
      muteBtn?.click();
    });
    await flush();
    expect(
      fake.received.some(
        (f) =>
          f.type === "proactive_action" &&
          f.action.action === "mute_source" &&
          f.action.muted === true,
      ),
    ).toBe(true);

    // Dismiss card
    const dismissBtn = card?.querySelector<HTMLButtonElement>("[data-proactive-dismiss]");
    act(() => {
      dismissBtn?.click();
    });
    await flush();
    expect(
      fake.received.some(
        (f) => f.type === "proactive_action" && f.action.action === "dismiss_briefing",
      ),
    ).toBe(true);
    expect(host.querySelector("[data-proactive-briefing-card]")).toBeNull();
  });

  it("says Open PR for a pull request link and Open link for a release link", async () => {
    const { host } = mountCard(true);
    await flush();
    act(() => {
      host.querySelector<HTMLButtonElement>("[data-proactive-show-more]")?.click();
    });
    const links = [...host.querySelectorAll<HTMLAnchorElement>("[data-proactive-open-pr]")].map((link) => [link.getAttribute("href"), link.textContent]);
    expect(links).toEqual([
      ["https://github.com/goat-si/goat/pull/4812", "Open PR"],
      ["https://github.com/goat-si/goat/releases/tag/v2.4.1", "Open link"],
    ]);
  });

  it("opens ProactiveDraftModal, prepares approvalNonce, and sends edited text with sha256 binding", async () => {
    const { fake, host } = mountCard(true);
    await flush();

    const draftBtn = host.querySelector<HTMLButtonElement>("[data-proactive-draft-reply]");
    expect(draftBtn).not.toBeNull();
    act(() => {
      draftBtn?.click();
    });
    await flush();

    const modal = document.body.querySelector<HTMLElement>("[data-proactive-draft-modal]");
    expect(modal).not.toBeNull();
    expect(modal?.textContent).toContain("#eng-releases");
    expect(modal?.textContent).toContain("Never sent automatically");
    expect(
      fake.received.some(
        (f) => f.type === "proactive_action" && f.action.action === "prepare_draft_send",
      ),
    ).toBe(true);

    const textarea = modal?.querySelector<HTMLTextAreaElement>("[data-proactive-draft-textarea]");
    expect(textarea).not.toBeNull();
    const edited = "Confirmed — migration passed and staging is green.";
    act(() => {
      if (textarea) setTextareaValue(textarea, edited);
    });

    const sendBtn = modal?.querySelector<HTMLButtonElement>("[data-proactive-draft-send]");
    expect(sendBtn?.disabled).toBe(false);
    act(() => {
      sendBtn?.click();
    });
    await flush();

    const sendFrame = fake.received.find(
      (f) => f.type === "proactive_action" && f.action.action === "send_draft",
    );
    expect(sendFrame).toBeDefined();
    if (sendFrame && sendFrame.type === "proactive_action" && sendFrame.action.action === "send_draft") {
      expect(sendFrame.action.text).toBe(edited);
      expect(sendFrame.action.approvedTextSha256).toBe(sha256HexUtf8(edited));
      expect(sendFrame.action.expectedChannelId).toBe("C08RELEASE");
      expect(sendFrame.action.approvalNonce).toMatch(/^nonce_demo_/);
    }
    expect(document.body.querySelector("[data-proactive-draft-modal]")).toBeNull();
  });

  it("renders ProactiveInspectorSection with pending draft review and Run briefing now", async () => {
    const { fake, host } = mountCard(true);
    await flush();

    const section = host.querySelector<HTMLElement>('[data-inspector-section="proactive"]');
    expect(section).not.toBeNull();
    expect(section?.querySelector("[data-proactive-inspector-draft]")).not.toBeNull();
    expect(section?.querySelector("[data-proactive-inspector-briefing]")).not.toBeNull();

    const runBtn = section?.querySelector<HTMLButtonElement>("[data-proactive-inspector-run]");
    act(() => {
      runBtn?.click();
    });
    await flush();
    expect(
      fake.received.some(
        (f) => f.type === "proactive_action" && f.action.action === "run_now",
      ),
    ).toBe(true);
    // Run now asks for recent items too, so a person testing it sees a briefing even with one unread.
    expect(
      fake.received.some(
        (f) => f.type === "proactive_action" && f.action.action === "run_now" && f.action.forceIncludeRecent === true,
      ),
    ).toBe(true);
    expect(section?.querySelector("[data-proactive-inspector-feedback]")?.textContent).toContain("Surfaced 4 updates.");
  });
});
