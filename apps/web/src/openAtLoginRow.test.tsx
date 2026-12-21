// @vitest-environment jsdom
// Settings > General > Open at login (Discussion #2667): hidden outside supported desktop builds, toggles cleanly on
// Windows/macOS, surfaces OS states/errors, and refreshes on window focus.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { V1I18n } from "./i18n.tsx";
import { OpenAtLoginRow } from "./OpenAtLoginRow.tsx";
import { parseDesktopLoginItemState } from "./openAtLogin.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type LoginItemBridge = {
  getLoginItemState: () => Promise<unknown>;
  setLoginItemEnabled: (enabled: boolean) => Promise<unknown>;
};

let cleanup: (() => void) | null = null;

function install(bridge: Partial<LoginItemBridge> | null) {
  const target = window as { goat2Desktop?: unknown };
  if (bridge === null) delete target.goat2Desktop;
  else {
    target.goat2Desktop = {
      platform: "win32",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      ...bridge,
    };
  }
}

async function render() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(OpenAtLoginRow)));
  });
  await act(async () => {
    await Promise.resolve();
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const toggleOf = (container: HTMLElement) =>
  container.querySelector<HTMLElement>('#open-at-login [role="switch"]');

beforeEach(() => {
  setWebLocaleForTest("en");
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        addEventListener() {},
        removeEventListener() {},
        addListener() {},
        removeListener() {},
      }),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  install(null);
  vi.unstubAllGlobals();
  setWebLocaleForTest(null);
});

describe("OpenAtLoginRow", () => {
  it("is absent in browsers, older desktop builds without the bridge, or unsupported/unpackaged builds", async () => {
    install(null);
    expect(toggleOf(await render())).toBeNull();
    cleanup?.();

    install({});
    expect(toggleOf(await render())).toBeNull();
    cleanup?.();

    install({
      getLoginItemState: async () => ({
        supported: false,
        enabled: false,
        systemState: null,
        unsupportedReason: "unpackaged",
        ok: true,
        errorCode: null,
      }),
      setLoginItemEnabled: async () => ({
        supported: false,
        enabled: false,
        systemState: null,
        unsupportedReason: "unpackaged",
        ok: false,
        errorCode: "unpackaged",
      }),
    });
    expect(toggleOf(await render())).toBeNull();
  });

  it("toggles open-at-login ON and OFF cleanly when supported on desktop", async () => {
    let enabled = false;
    const getLoginItemState = vi.fn(async () => ({
      supported: true,
      enabled,
      systemState: enabled ? "enabled" : "disabled",
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    }));
    const setLoginItemEnabled = vi.fn(async (next: boolean) => {
      enabled = next;
      return {
        supported: true,
        enabled,
        systemState: enabled ? "enabled" : "disabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      };
    });
    install({ getLoginItemState, setLoginItemEnabled });
    const container = await render();

    const toggle = toggleOf(container);
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).toContain("Open at login");

    await act(async () => {
      toggle?.click();
    });
    expect(setLoginItemEnabled).toHaveBeenCalledWith(true);
    expect(toggleOf(container)?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      toggleOf(container)?.click();
    });
    expect(setLoginItemEnabled).toHaveBeenCalledWith(false);
    expect(toggleOf(container)?.getAttribute("aria-checked")).toBe("false");
  });

  it("surfaces OS refusal, disabled_by_os, requires_approval, and refreshes on window focus", async () => {
    const states = [
      {
        supported: true,
        enabled: true,
        systemState: "disabled_by_os",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      },
      {
        supported: true,
        enabled: true,
        systemState: "requires_approval",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      },
    ];
    const getLoginItemState = vi.fn(async () => states.shift() ?? null);
    const setLoginItemEnabled = vi.fn(async () => ({
      supported: true,
      enabled: false,
      systemState: "disabled",
      unsupportedReason: null,
      ok: false,
      errorCode: "os_refused",
    }));
    install({ getLoginItemState, setLoginItemEnabled });
    const container = await render();

    expect(container.textContent).toContain("Turned off in your system's startup settings.");

    await act(async () => {
      toggleOf(container)?.click();
    });
    expect(container.textContent).toContain("Could not update the open-at-login setting on this computer.");
    expect(toggleOf(container)?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(getLoginItemState).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Waiting for approval in System Settings");
  });

  it("renders Korean localization cleanly", async () => {
    setWebLocaleForTest("ko");
    install({
      getLoginItemState: async () => ({
        supported: true,
        enabled: true,
        systemState: "enabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      }),
      setLoginItemEnabled: async (next: boolean) => ({
        supported: true,
        enabled: next,
        systemState: next ? "enabled" : "disabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      }),
    });
    const container = await render();
    expect(container.textContent).toContain("로그인 시 자동으로 열기");
    expect(toggleOf(container)?.getAttribute("aria-checked")).toBe("true");
  });

  it("keeps last known state on revisit without unmounting and preserves switch position on unknown write failure", async () => {
    let resolveSecondRead: ((value: unknown) => void) | null = null;
    let reads = 0;
    const bridge: LoginItemBridge = {
      getLoginItemState: vi.fn(() => {
        reads += 1;
        if (reads === 1) {
          return Promise.resolve({
            supported: true,
            enabled: true,
            systemState: "enabled",
            unsupportedReason: null,
            ok: true,
            errorCode: null,
          });
        }
        return new Promise((resolve) => {
          resolveSecondRead = resolve;
        });
      }),
      setLoginItemEnabled: vi.fn(async () => ({
        supported: true,
        enabled: false,
        systemState: null,
        unsupportedReason: null,
        ok: false,
        errorCode: "write_failed",
      })),
    };
    // Keep the exact same bridge reference across unmount/remount (simulating navigating away and back to Settings).
    const target = window as { goat2Desktop?: unknown };
    target.goat2Desktop = {
      platform: "win32",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      ...bridge,
    };
    const first = await render();
    expect(toggleOf(first)?.getAttribute("aria-checked")).toBe("true");
    cleanup?.();
    cleanup = null;

    // Remount before the background refresh resolves: row must stay mounted with its last known state.
    const second = await render();
    expect(toggleOf(second)).not.toBeNull();
    expect(toggleOf(second)?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      resolveSecondRead?.({
        supported: true,
        enabled: true,
        systemState: "enabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      });
    });

    // Double-failure write (write threw and fallback read threw -> systemState: null): keep ON visual and disable.
    await act(async () => {
      toggleOf(second)?.click();
    });
    expect(toggleOf(second)?.getAttribute("aria-checked")).toBe("true");
    expect(toggleOf(second)?.getAttribute("aria-disabled")).toBe("true");
    expect(second.textContent).toContain("Could not update the open-at-login setting on this computer.");
  });
});

describe("parseDesktopLoginItemState", () => {
  it("accepts only well-formed desktop payloads", () => {
    expect(
      parseDesktopLoginItemState({
        supported: true,
        enabled: true,
        systemState: "enabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      }),
    ).toEqual({
      supported: true,
      enabled: true,
      systemState: "enabled",
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    });
    for (const bad of [
      null,
      "enabled",
      { supported: true },
      { supported: true, enabled: "yes", systemState: "enabled", unsupportedReason: null, ok: true, errorCode: null },
      { supported: true, enabled: true, systemState: "unknown", unsupportedReason: null, ok: true, errorCode: null },
      { supported: false, enabled: false, systemState: null, unsupportedReason: "other", ok: true, errorCode: null },
      { supported: true, enabled: false, systemState: null, unsupportedReason: null, ok: false, errorCode: "boom" },
    ]) {
      expect(parseDesktopLoginItemState(bad)).toBeNull();
    }
  });
});
