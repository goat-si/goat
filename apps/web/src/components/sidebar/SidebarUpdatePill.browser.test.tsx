import type { DesktopBridge, DesktopUpdateState } from "@goat/contracts";
import { gtFallback } from "gt-react";
import { describe, expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

import { act, render } from "../../../test/render";
import { clearDismissedDownloadFailure } from "../../state/desktopUpdate";
import { installLocalUpdate, SidebarUpdatePill } from "./SidebarUpdatePill";
import type { UpdatePreStagingProgress } from "./updatePreStaging";

const mocks = vi.hoisted(() => {
  const listeners = new Set<() => void>();
  return {
    update: null as DesktopUpdateState | null,
    preStageProgress: null as UpdatePreStagingProgress | null,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    notify: () => {
      for (const listener of listeners) listener();
    },
  };
});
vi.mock("../../state/desktopUpdate", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../state/desktopUpdate")>()),
  useDesktopUpdateState: (await import("react")).useSyncExternalStore.bind(
    null,
    mocks.subscribe,
    () => mocks.update,
  ),
}));
// The pill only renders in the desktop app.
vi.mock("../../env", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../env")>()),
  isElectron: true,
}));
vi.mock("./useUpdateEverything", async (original) => ({
  ...(await original<typeof import("./useUpdateEverything")>()),
  useUpdateEverything: () => ({ hasUpdates: false, summary: "", lines: [], restarts: [] }),
}));
vi.mock("./updatePreStaging", async (original) => {
  const { useSyncExternalStore } = await import("react");
  return {
    ...(await original<typeof import("./updatePreStaging")>()),
    useUpdatePreStaging: (downloadedVersion: string | null) => {
      const progress = useSyncExternalStore(mocks.subscribe, () => mocks.preStageProgress);
      return downloadedVersion !== null && progress?.version === downloadedVersion
        ? progress
        : null;
    },
  };
});

function nightlyUpdate(releaseNotes: DesktopUpdateState["releaseNotes"]): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle",
    pendingRestartReason: null,
    pendingUpdate: null,
    recoveryStatus: null,
    enabled: true,
    status: "available",
    channel: "nightly",
    currentVersion: "0.0.50-nightly.1",
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    availableVersion: "0.0.50-nightly.2",
    downloadedVersion: null,
    releaseNotes,
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: null,
    message: null,
    errorContext: null,
    canRetry: false,
  };
}

const RELEASE_NOTES: DesktopUpdateState["releaseNotes"] = [
  { version: "0.0.50-nightly.2", items: ["Faster sidebar."], totalItems: 1 },
];

function setup(
  update: DesktopUpdateState | null,
  preStageProgress: UpdatePreStagingProgress | null = null,
) {
  mocks.update = update;
  mocks.preStageProgress = preStageProgress;
}

function publishPreStage(preStageProgress: UpdatePreStagingProgress | null) {
  return act(() => {
    mocks.preStageProgress = preStageProgress;
    mocks.notify();
  });
}

function publish(update: DesktopUpdateState | null) {
  return act(() => {
    if (update) clearDismissedDownloadFailure(update);
    mocks.update = update;
    mocks.notify();
  });
}

const releaseNotes = () => document.querySelector('[aria-label="Update release notes"]');

describe("SidebarUpdatePill release notes", () => {
  it("keeps a dismissed offer quiet and surfaces a subsequent download failure", async () => {
    sessionStorage.removeItem("desktop-update-notice");
    const update = nightlyUpdate([]);
    setup(update);
    await using _screen = await render(<SidebarUpdatePill />);
    const notice = () => document.querySelector('aside[aria-label="Update available"]');
    const versionChange = `${update.currentVersion}→${update.availableVersion}`;
    expect(notice()?.textContent).toContain(versionChange);
    await userEvent.click(notice()!.querySelector('button[aria-label="Close"]')!);
    await publish({ ...update, status: "downloading", downloadPercent: 80 });
    expect(notice()).toBeNull();
    await publish({ ...update, errorContext: "download", canRetry: true });
    expect(notice()?.textContent).toContain("Retry");
    expect(notice()?.textContent).toContain(versionChange);
    sessionStorage.removeItem("desktop-update-notice");
  });

  it("shows each new failure after a dismissed retry without reopening the offer (#3808)", async () => {
    sessionStorage.removeItem("desktop-update-notice");
    const update = nightlyUpdate([]);
    const failure = {
      ...update,
      errorContext: "download" as const,
      canRetry: true,
      message: "offline",
    };
    setup(failure);
    await using _screen = await render(<SidebarUpdatePill />);
    const notice = () => document.querySelector('aside[aria-label="Update available"]');
    expect(notice()?.textContent).toContain("Retry");
    await userEvent.click(notice()!.querySelector('button[aria-label="Close"]')!);
    await publish({ ...update, status: "downloading", downloadPercent: 20 });
    expect(notice()).toBeNull();
    await publish(failure);
    expect(notice()?.textContent).toContain("Retry");
    sessionStorage.removeItem("desktop-update-notice");
  });

  it("keeps a dismissed failure hidden across remounts until a new failure", async () => {
    sessionStorage.removeItem("desktop-update-notice");
    sessionStorage.removeItem("desktop-update-failure-dismissed");
    const update = nightlyUpdate([]);
    const failure = { ...update, errorContext: "download" as const, canRetry: true };
    setup(failure);
    const notice = () => document.querySelector('aside[aria-label="Update available"]');
    {
      await using _screen = await render(<SidebarUpdatePill />);
      expect(notice()?.textContent).toContain("Retry");
      await userEvent.click(notice()!.querySelector('button[aria-label="Close"]')!);
      expect(notice()).toBeNull();
    }
    {
      await using _screen = await render(<SidebarUpdatePill />);
      expect(notice()).toBeNull();
      await publish({ ...update, status: "downloading", downloadPercent: 20 });
      await publish(failure);
      expect(notice()?.textContent).toContain("Retry");
      await userEvent.click(notice()!.querySelector('button[aria-label="Close"]')!);
    }
    await publish({ ...update, status: "downloading", downloadPercent: 20 });
    await publish(failure);
    {
      await using _screen = await render(<SidebarUpdatePill />);
      expect(notice()?.textContent).toContain("Retry");
    }
    sessionStorage.removeItem("desktop-update-notice");
    sessionStorage.removeItem("desktop-update-failure-dismissed");
  });

  it("closes when the release notes stop applying", async () => {
    setup(nightlyUpdate(RELEASE_NOTES));
    await using _screen = await render(<SidebarUpdatePill />);
    await userEvent.tab();
    await vi.waitFor(() => expect(releaseNotes()).not.toBeNull());

    await publish(nightlyUpdate([]));
    await vi.waitFor(() => expect(releaseNotes()).toBeNull());
  });

  it("opens when release notes arrive while the trigger has keyboard focus", async () => {
    setup(nightlyUpdate([]));
    await using _screen = await render(<SidebarUpdatePill />);
    await userEvent.tab();
    expect(releaseNotes()).toBeNull();

    await publish(nightlyUpdate(RELEASE_NOTES));
    await vi.waitFor(() => expect(releaseNotes()).not.toBeNull());
  });

  it("shows pre-staging progress on a downloaded update without blocking restart and hides it when total is 0", async () => {
    sessionStorage.removeItem("desktop-update-notice");
    const downloaded: DesktopUpdateState = {
      ...nightlyUpdate([]),
      status: "downloaded",
      downloadedVersion: "0.0.50-nightly.2",
    };
    setup(downloaded, {
      version: "0.0.50-nightly.2",
      total: 0,
      prepared: 0,
      failed: 0,
      inFlight: 0,
    });
    await using _screen = await render(<SidebarUpdatePill />);
    const notice = () => document.querySelector('aside[aria-label="Update available"]');
    expect(notice()?.textContent).not.toContain("prepared");

    await publishPreStage({
      version: "0.0.50-nightly.2",
      total: 3,
      prepared: 1,
      failed: 0,
      inFlight: 2,
    });
    expect(notice()?.textContent).toContain("1/3 hosts prepared");
    const restartButton = notice()?.querySelector('button:not([aria-label="Close"])');
    expect(restartButton?.textContent).toContain("Restart to update");
    expect((restartButton as HTMLButtonElement | null)?.disabled).toBe(false);

    await publishPreStage({
      version: "0.0.50-nightly.2",
      total: 3,
      prepared: 3,
      failed: 0,
      inFlight: 0,
    });
    expect(notice()?.textContent).toContain("3/3 hosts prepared");
    sessionStorage.removeItem("desktop-update-notice");
  });
});

it("reports a refused install refresh timeout as an error", async () => {
  const message = "Desktop update check on channel nightly did not finish within 2 minutes.";
  const bridge = {
    onUpdateState: () => () => {},
    installUpdate: async () => ({
      accepted: false,
      completed: false,
      state: {
        ...nightlyUpdate([]),
        status: "downloaded",
        downloadedVersion: "0.0.50-nightly.2",
        errorContext: "install",
        canRetry: true,
        message,
      },
    }),
  } satisfies Pick<DesktopBridge, "installUpdate" | "onUpdateState">;
  const reportError = vi.fn();
  expect(
    await installLocalUpdate(bridge as unknown as DesktopBridge, gtFallback, reportError),
  ).toBe(false);
  expect(reportError).toHaveBeenCalledExactlyOnceWith("Could not install update", message);
});
