// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  PasskeysStatusRow,
  type DesktopPasskeyStateSnapshot,
  type DesktopPasskeysBridge,
} from "./PasskeysStatusRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

async function render(node: ReactNode): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
}

describe("PasskeysStatusRow", () => {
  it("loads live status from the desktop preload bridge and reacts to state updates", async () => {
    let listener: ((state: DesktopPasskeyStateSnapshot) => void) | null = null;
    const unsubscribe = vi.fn();
    const initialSnapshot: DesktopPasskeyStateSnapshot = {
      status: {
        available: false,
        platform: "mac_os",
        supportsAssertion: false,
        supportsRegistration: false,
        requiresUserPresence: true,
        unavailableReason: "Waiting for macOS passkey bridge socket",
      },
      activePrompt: null,
    };
    const bridge: DesktopPasskeysBridge = {
      getStatus: vi.fn(async () => initialSnapshot),
      cancel: vi.fn(async () => ({ cancelled: false })),
      onState: vi.fn((cb) => {
        listener = cb;
        return unsubscribe;
      }),
    };

    const container = await render(<PasskeysStatusRow bridge={bridge} />);
    await flush();

    expect(container.textContent).toContain("macOS passkey bridge socket is not running.");

    await act(async () => {
      listener?.({
        status: {
          available: true,
          platform: "mac_os",
          supportsAssertion: true,
          supportsRegistration: true,
          requiresUserPresence: true,
          unavailableReason: null,
        },
        activePrompt: null,
      });
    });

    expect(container.textContent).toContain("Ready");
    expect(container.querySelector("[data-passkeys-unavailable-reason]")).toBeNull();

    // Unmount cleans up subscription
    const unmount = cleanups.pop();
    unmount?.();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
  });
});
