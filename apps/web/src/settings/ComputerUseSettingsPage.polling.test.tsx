// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { CommandResult } from "../host/wire.ts";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_PERMISSIONS: ComputerUsePermissions = {
  platform: "macos",
  state: "ready",
  accessibility: "granted",
  screenRecording: "granted",
  nextStep: null,
  panes: {
    accessibility: {
      url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
      name: "Accessibility",
    },
    screenRecording: {
      url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
      name: "Screen Recording",
    },
  },
  grantee: {
    name: "GOAT Computer Use",
    bundleId: "si.goat.desktop.nightly.computer-use",
  },
  checkedAt: 1730000000000,
};

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function makePermissionReply(checkedAt: number): CommandResult {
  return {
    type: "command_result",
    reqId: `perm-${checkedAt}`,
    ok: true,
    value: { computerUsePermissions: { ...BASE_PERMISSIONS, checkedAt } },
  };
}

function findCheckAgainButton(el: HTMLElement): HTMLButtonElement | undefined {
  return [...el.querySelectorAll<HTMLButtonElement>("button")].find((btn) => {
    const label = btn.textContent?.trim();
    return label === "Check again" || label === "Checking…";
  });
}

function mountSettings(commandImpl: HostClient["command"]) {
  Object.defineProperty(window, "goat2Desktop", {
    configurable: true,
    value: { platform: "darwin" },
  });
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");

  const mockClient = {
    getSnapshot: () => ({
      connection: "open" as const,
      everConnected: true,
      state: { cards: {}, threadOrder: [] },
    }),
    subscribe: () => () => {},
    watchSettings: (cb: (next: { computerUseEnabled: boolean } | null) => void) => {
      cb({ computerUseEnabled: true });
      return () => {};
    },
    watchPermissionsCapability: (cb: (enabled: boolean | null) => void) => {
      cb(true);
      return () => {};
    },
    watchComputerUseAppsCapability: (cb: (enabled: boolean | null) => void) => {
      cb(false);
      return () => {};
    },
    command: commandImpl,
    updateSettings: vi.fn(),
    setDocumentHidden: () => {},
  } as unknown as HostClient;

  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(
      <HostProvider value={{ client: mockClient, now: () => new Date(), desktop: true, build: null }}>
        <ComputerUseSettingsMain />
      </HostProvider>,
    );
  });
  return container;
}

describe("ComputerUseSettingsPage permission polling busy state", () => {
  it("keeps 'Check again' stable across 1500ms background polls and only shows 'Checking…' on initial load or manual click", async () => {
    vi.useFakeTimers();
    const pending: Array<ReturnType<typeof createDeferred<CommandResult>>> = [];
    const command = vi.fn<HostClient["command"]>(() => {
      const deferred = createDeferred<CommandResult>();
      pending.push(deferred);
      return deferred.promise;
    });

    const el = mountSettings(command);

    // 1. Initial load while permissions === null shows "Checking…" until settled.
    expect(command).toHaveBeenCalledTimes(1);
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Checking…");
    expect(findCheckAgainButton(el)?.disabled).toBe(true);

    await act(async () => {
      pending.shift()!.resolve(makePermissionReply(1730000001000));
      await Promise.resolve();
    });
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");
    expect(findCheckAgainButton(el)?.disabled).toBe(false);

    // 2. Repeated 1500ms background polls must NOT flicker "Checking…" while in-flight or when settled.
    for (let tick = 1; tick <= 3; tick++) {
      act(() => {
        vi.advanceTimersByTime(1500);
      });
      expect(command).toHaveBeenCalledTimes(1 + tick);
      expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");
      expect(findCheckAgainButton(el)?.disabled).toBe(false);

      await act(async () => {
        pending.shift()!.resolve(makePermissionReply(1730000001000 + tick * 1500));
        await Promise.resolve();
      });
      expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");
      expect(findCheckAgainButton(el)?.disabled).toBe(false);
    }

    // 3. Explicit click on "Check again" shows "Checking…" while in-flight and returns to "Check again" when settled.
    act(() => {
      findCheckAgainButton(el)!.click();
    });
    expect(command).toHaveBeenCalledTimes(5);
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Checking…");
    expect(findCheckAgainButton(el)?.disabled).toBe(true);

    await act(async () => {
      pending.shift()!.resolve(makePermissionReply(1730000009000));
      await Promise.resolve();
    });
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");
    expect(findCheckAgainButton(el)?.disabled).toBe(false);
  });

  it("does not let an in-flight background poll clear 'Checking…' before a manual check completes", async () => {
    vi.useFakeTimers();
    const pending: Array<ReturnType<typeof createDeferred<CommandResult>>> = [];
    const command = vi.fn<HostClient["command"]>(() => {
      const deferred = createDeferred<CommandResult>();
      pending.push(deferred);
      return deferred.promise;
    });

    const el = mountSettings(command);

    // Finish initial load.
    await act(async () => {
      pending.shift()!.resolve(makePermissionReply(1730000001000));
      await Promise.resolve();
    });
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");

    // Start a silent 1500ms background poll and leave it in-flight.
    act(() => {
      vi.advanceTimersByTime(1500);
    });
    expect(command).toHaveBeenCalledTimes(2);
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");

    // User clicks "Check again" while the silent poll is still in-flight.
    act(() => {
      findCheckAgainButton(el)!.click();
    });
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Checking…");
    expect(findCheckAgainButton(el)?.disabled).toBe(true);

    // Silent background poll finishes: must queue the manual check and KEEP "Checking…" active!
    await act(async () => {
      pending.shift()!.resolve(makePermissionReply(1730000002500));
      await Promise.resolve();
    });
    expect(command).toHaveBeenCalledTimes(3);
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Checking…");
    expect(findCheckAgainButton(el)?.disabled).toBe(true);

    // Manual check finishes: now button returns to "Check again".
    await act(async () => {
      pending.shift()!.resolve(makePermissionReply(1730000003000));
      await Promise.resolve();
    });
    expect(findCheckAgainButton(el)?.textContent?.trim()).toBe("Check again");
    expect(findCheckAgainButton(el)?.disabled).toBe(false);
  });

  it("clears 'Checking…' cleanly if the poller is stopped mid-manual-check (e.g. host client swap)", async () => {
    vi.useFakeTimers();
    const { startComputerUsePermissionPolling } = await import("./computerUsePermissionPoller.ts");
    const pending: Array<ReturnType<typeof createDeferred<CommandResult>>> = [];
    const busyStates: boolean[] = [];
    let hasPerms = true;

    const controller = startComputerUsePermissionPolling({
      sendCommand: () => {
        const d = createDeferred<CommandResult>();
        pending.push(d);
        return d.promise;
      },
      hasPermissions: () => hasPerms,
      pollWhileUnfocused: () => false,
      onResult: () => {
        hasPerms = true;
      },
      onError: () => {},
      onBusyChange: (busy) => {
        busyStates.push(busy);
      },
    });

    // Initial silent poll started because permissions already existed.
    expect(busyStates).toEqual([]);
    // User triggers manual check while silent poll is in-flight -> busy becomes true.
    controller.trigger({ showBusy: true, force: true });
    expect(busyStates).toEqual([true]);

    // Poller is disposed before the in-flight request settles -> busy must reset to false.
    controller.stop();
    expect(busyStates).toEqual([true, false]);

    // Settling the disposed promise must not emit duplicate busy changes.
    pending.shift()!.resolve(makePermissionReply(1730000004000));
    await Promise.resolve();
    expect(busyStates).toEqual([true, false]);
  });
});
