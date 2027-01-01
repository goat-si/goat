// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { createDesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import type { DesktopUpdateState } from "../env.d.ts";
import { UpdateButton } from "./UpdateButton.tsx";

it("keeps the app and stale core visible without offering installation outside the fleet rail", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const state: DesktopUpdateState = {
    epoch: "app", seq: 1, status: "ready", enabled: true, channel: "latest", currentVersion: "2.0.0",
    stagedVersion: "2.1.0", availableVersion: "2.1.0", downloadedVersion: "2.1.0", installPolicy: "install-on-quit",
    hostCore: { runningVersion: "1.8.0", shippedVersion: "2.0.0", replaceQueued: true, busyThreads: 1 },
    hostArch: "arm64", appArch: "arm64", runningUnderArm64Translation: false, releaseNotes: [], omittedReleaseCount: 0,
    downloadPercent: null, checkedAt: null, message: null, errorContext: null, canRetry: false, pendingRestartReason: null,
    pendingUpdate: null, recoveryStatus: null,
  };
  const installUpdate = vi.fn();
  let push!: (next: DesktopUpdateState) => void;
  const store = createDesktopUpdatesStore(() => ({
    getUpdateState: async () => state, installUpdate, onUpdateState: listener => { push = listener; return () => {}; },
  }));
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  try {
    await act(async () => root.render(<UpdateButton side="bottom" store={store} />));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    const trigger = container.querySelector("button");
    expect(trigger?.getAttribute("aria-label")).toBe("Host core restart required");
    await act(async () => trigger?.click());
    const warning = document.querySelector('[role="alert"]');
    expect(warning?.textContent).toContain("1.8.0 → 2.0.0");
    expect(warning?.textContent).toContain("2.1.0");
    expect(document.querySelector("[data-update-ready-restart]")).toBeNull();
    act(() => push({ ...state, seq: 2, hostCore: null }));
    expect(document.querySelector('[role="alert"], [data-update-ready-restart]')).toBeNull();
    expect(container.querySelector("button")?.getAttribute("aria-label")).toBe("Restart to update");
    expect(installUpdate).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    container.remove();
    vi.unstubAllGlobals();
  }
});
