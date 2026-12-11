// @vitest-environment jsdom
// Settings › About › Updates in the desktop app, through the real desktop update hook: after an update the Windows
// installer refused, the page says why and names the folder (#4262) instead of nothing.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AboutSettingsMain } from "./AboutSettingsPage.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const LEFTOVER = "C:\\Users\\Jane Doe\\AppData\\Local\\Programs\\GOAT 2 (Nightly).update-old";

function desktopState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle", pendingUpdate: null, recoveryStatus: null, hostArch: "x64", appArch: "x64",
    runningUnderArm64Translation: false, enabled: true, status: "downloaded", channel: "nightly",
    currentVersion: "0.1.0-nightly.20261207.3", availableVersion: "0.1.0-nightly.20261207.4",
    downloadedVersion: "0.1.0-nightly.20261207.4", releaseNotes: [], omittedReleaseCount: 0, downloadPercent: 100,
    checkedAt: null, message: null, errorContext: null, canRetry: true, pendingRestartReason: null, ...over,
  };
}

const cleanups: Array<() => void> = [];
beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

async function mount(state: DesktopUpdateState): Promise<HTMLElement> {
  const bridge = {
    getUpdateState: vi.fn(async () => state),
    onUpdateState: vi.fn(() => () => {}),
  };
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: bridge });
  cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  await act(async () => { root.render(<AboutSettingsMain />); });
  // The About screen is a lazy v1 surface: wait until its Updates row shows the desktop state.
  await vi.waitFor(async () => {
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector("[data-install-policy] ")).not.toBeNull();
  }, { timeout: 10_000 });
  return container;
}

describe("Settings › Updates after a Windows update that did not install", () => {
  it("#4262: shows the installer's message with the folder in the way, in the person's language", async () => {
    const el = await mount(desktopState({
      notAppliedVersion: "0.1.0-nightly.20261207.4",
      lastInstallFailure: { version: "0.1.0-nightly.20261207.4", installerExitCode: 6, folder: LEFTOVER },
    }));
    const alert = el.querySelector<HTMLElement>("[data-update-failure]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toBe(
      "Update v0.1.0-nightly.20261207.4 did not install because a folder from an earlier update is in the way: " +
        LEFTOVER + ". Move it somewhere else, then install the update again.",
    );
    act(() => setWebLocaleForTest("ko"));
    expect(el.querySelector("[data-update-failure]")?.textContent).toContain(LEFTOVER);
    expect(el.querySelector("[data-update-failure]")?.textContent).toContain("이전 업데이트의 폴더가 남아 있어서");
  });

  it("allows changing the install policy while checking for updates", async () => {
    const el = await mount(desktopState({ status: "checking" }));
    const policy = el.querySelector<HTMLButtonElement>('[data-install-policy="paused"]');
    expect(policy).not.toBeNull();
    expect(policy?.disabled).toBe(false);
  });

  it("says nothing extra when the last update did not fail", async () => {
    const el = await mount(desktopState());
    expect(el.querySelector("[data-update-failure]")).toBeNull();
  });
});
