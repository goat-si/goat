// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ProactiveAction, ProactiveWatchRule } from "@goat2/contracts-rs";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { hasUnsavedSettingsDraft } from "../settingsUnsavedDraft.ts";
import { parseWatch, ProactiveWatchList } from "./ProactiveWatchList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = new Date("2026-12-23T09:00:00.000Z");
const rule = (id: string, more: Partial<ProactiveWatchRule> = {}): ProactiveWatchRule => ({
  id, terms: ["outage"], muted: false, addedAtMs: 1, ...more,
});
let cleanup: (() => void) | null = null;

function mount(watches: ProactiveWatchRule[], saved = true) {
  const sent: ProactiveAction[] = [];
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const settings = { ...DEFAULT_PROACTIVE_BOT_SETTINGS, sources: { ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources, watches } };
  act(() => {
    root.render(
      <ProactiveWatchList
        settings={settings}
        disabled={false}
        now={NOW}
        inputStyle={{}}
        onAction={async (action) => {
          sent.push(action);
          return saved;
        }}
      />,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  const press = (label: string) =>
    act(async () => {
      [...host.querySelectorAll("button")].find((b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === label)?.click();
    });
  const type = (selector: string, value: string) =>
    act(() => {
      const input = host.querySelector<HTMLInputElement>(selector)!;
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  return { host, sent, press, type };
}

beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
});

describe("ProactiveWatchList", () => {
  it("reads words and one address from what was typed", () => {
    expect(parseWatch(" , ")).toBeNull();
    expect(parseWatch("outage, price drop")).toEqual({ terms: ["outage", "price drop"] });
    expect(parseWatch("https://a.com/feed, release")).toEqual({ terms: ["release"], url: "https://a.com/feed" });
  });

  it("shows a rule with its end and never the query of its address", () => {
    const { host } = mount([
      rule("a", { terms: ["release"], url: "https://a.com/feed?q=mine", expiresAtMs: NOW.getTime() - 1 }),
      rule("b", { expiresAtMs: NOW.getTime() + 86_400_000 }),
    ]);
    expect(host.querySelector('[data-proactive-watch="a"]')?.textContent).toMatch(/^a\.com\/feed \(release\)Ended /u);
    expect(host.querySelector('[data-proactive-watch="b"]')?.textContent).toMatch(/^outageEnds /u);
    expect(host.textContent).not.toContain("q=mine");
  });

  it("adds, mutes, unmutes and removes one rule at a time", async () => {
    const { host, sent, press, type } = mount([rule("a"), rule("b", { terms: ["hiring"], muted: true })]);
    await press("Mute outage");
    await press("Unmute hiring");
    await press("Remove outage");
    type("[data-proactive-watch-end]", "2026-12-31");
    expect(hasUnsavedSettingsDraft()).toBe(true);
    type("[data-proactive-watch-input]", "release");
    await press("Add");
    expect(hasUnsavedSettingsDraft()).toBe(false);
    expect(sent).toEqual([
      { action: "set_watch_muted", watchId: "a", muted: true },
      { action: "set_watch_muted", watchId: "b", muted: false },
      { action: "remove_watch", watchId: "a" },
      { action: "add_watch", terms: ["release"], expiresAtMs: new Date("2026-12-31T23:59:59").getTime() },
    ]);
    expect(host.querySelector<HTMLInputElement>("[data-proactive-watch-input]")?.value).toBe("");
  });

  it("keeps what was typed when it was not saved", async () => {
    const { host, press, type } = mount([], false);
    type("[data-proactive-watch-input]", "https://10.0.0.1/");
    await press("Add");
    expect(hasUnsavedSettingsDraft()).toBe(true);
    expect(host.querySelector<HTMLInputElement>("[data-proactive-watch-input]")?.value).toBe("https://10.0.0.1/");
  });
});
