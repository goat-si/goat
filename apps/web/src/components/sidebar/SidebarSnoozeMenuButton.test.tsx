// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { EnvironmentId } from "@goat2/contracts";
import type { SnoozePreset } from "@goat2/client-runtime/state/thread-settled";
import { CustomSnoozeDialogHost, prefetchCustomSnoozeDialog } from "../CustomSnoozeDialogHost";
import { formatShortTimestamp } from "../../timestampFormat";
import {
  __resetSnoozeSettingsCacheForTests,
  __liveSnoozeHostForTests,
  updateSnoozeSettings,
} from "../../generalSnoozePrefs";
import { V1I18n } from "../../i18n";
import { setGoat2Navigator, type NavigateOptions } from "../../npm-shims/tanstack-react-router";
import { SnoozeMenuButton } from "./SidebarSnoozeMenuButton";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => prefetchCustomSnoozeDialog(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = "env_local" as EnvironmentId;
const BASE_NOW = new Date("2026-11-30T09:00:00.000Z");

let cleanup: (() => void) | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetSnoozeSettingsCacheForTests();
    __liveSnoozeHostForTests();
  setGoat2Navigator(() => {});
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  __resetSnoozeSettingsCacheForTests();
    __liveSnoozeHostForTests();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
});

function mountButton(options: {
  open: boolean;
  onSnooze: (preset: Pick<SnoozePreset, "snoozedUntil">) => void;
  timestampFormat?: "locale" | "12-hour" | "24-hour";
  withCustomDialog?: boolean;
}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const tree = createElement(
    V1I18n,
    null,
    createElement(SnoozeMenuButton, {
      open: options.open,
      onOpenChange: () => {},
      onSnooze: options.onSnooze,
      timestampFormat: options.timestampFormat ?? "24-hour",
      environmentId: ENV_ID,
    }),
    options.withCustomDialog ? createElement(CustomSnoozeDialogHost) : null,
  );
  act(() => root.render(tree));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

function menuItems(): HTMLElement[] {
  return [...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')];
}

describe("SidebarSnoozeMenuButton", () => {
  it("renders custom presets from updateSnoozeSettings reactively and computes click-time snooze deadline", () => {
    vi.useFakeTimers();
    vi.setSystemTime(BASE_NOW);

    expect(
      updateSnoozeSettings({
        snoozePresets: [
          { kind: "after", minutes: 90 },
          { kind: "after", minutes: 20 },
        ],
      }),
    ).toBe(true);

    const onSnooze = vi.fn();
    mountButton({ open: true, onSnooze, timestampFormat: "24-hour" });

    const initialTexts = menuItems().map((el) => el.textContent?.trim() ?? "");
    expect(initialTexts).toHaveLength(3);
    expect(initialTexts[0]).toContain("In 20 minutes");
    expect(initialTexts[0]).toContain(
      formatShortTimestamp(new Date(BASE_NOW.getTime() + 20 * 60_000).toISOString(), "24-hour"),
    );
    expect(initialTexts[1]).toContain("In 90 minutes");
    expect(initialTexts[2]).toBe("Custom…");

    // Live reactive update while mounted: replaces presets via updateSnoozeSettings.
    act(() => {
      updateSnoozeSettings({
        snoozePresets: [{ kind: "after", minutes: 35 }],
      });
    });

    const updatedItems = menuItems();
    expect(updatedItems).toHaveLength(2);
    expect(updatedItems[0]?.textContent).toContain("In 35 minutes");
    expect(updatedItems[1]?.textContent?.trim()).toBe("Custom…");

    // Advance clock by 3 minutes before clicking so duration re-resolves from click time.
    vi.advanceTimersByTime(3 * 60_000);
    act(() => {
      updatedItems[0]!.click();
    });

    const expectedDeadline = new Date(BASE_NOW.getTime() + (3 + 35) * 60_000).toISOString();
    expect(onSnooze).toHaveBeenCalledTimes(1);
    expect(onSnooze).toHaveBeenCalledWith(expect.objectContaining({ snoozedUntil: expectedDeadline }));
  });

  it("keeps Custom… intact even with empty presets and opens CustomSnoozeDialog with Edit snooze options link", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(BASE_NOW);

    expect(updateSnoozeSettings({ snoozePresets: [] })).toBe(true);

    const navigated: NavigateOptions[] = [];
    setGoat2Navigator((opts) => navigated.push(opts));

    const onSnooze = vi.fn();
    mountButton({ open: true, onSnooze, withCustomDialog: true });

    const items = menuItems();
    expect(items.map((el) => el.textContent?.trim())).toEqual(["Custom…"]);

    await act(async () => {
      items[0]!.click();
      await Promise.resolve();
    });

    // CustomSnoozeDialog renders with "Edit snooze options" pointing to /settings/general#snooze-options.
    const editBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Edit snooze options"),
    );
    expect(editBtn).toBeDefined();

    await act(async () => {
      editBtn!.click();
      await Promise.resolve();
    });

    expect(navigated).toEqual([{ to: "/settings/general", hash: "snooze-options" }]);
    expect(onSnooze).not.toHaveBeenCalled();
  });
});
