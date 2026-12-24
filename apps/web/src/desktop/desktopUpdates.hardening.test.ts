import { describe, expect, it } from "vitest";
import type { DesktopUpdateState } from "../env.d.ts";
import { describeDesktopUpdateStatus, describeLastInstallFailure } from "./desktopUpdates.ts";

function baseState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    epoch: "epoch-1",
    seq: 1,
    installPolicy: "restart-when-idle",
    pendingUpdate: null,
    recoveryStatus: null,
    hostArch: "arm64",
    appArch: "arm64",
    runningUnderArm64Translation: false,
    enabled: true,
    status: "idle",
    channel: "latest",
    currentVersion: "1.0.0",
    availableVersion: null,
    downloadedVersion: null,
    stagedVersion: null,
    stagingPhase: null,
    preStaged: false,
    progress: null,
    restart: null,
    errorDetail: null,
    releaseNotes: [],
    omittedReleaseCount: 0,
    downloadPercent: null,
    checkedAt: null,
    message: null,
    errorContext: null,
    canRetry: false,
    pendingRestartReason: null,
    ...over,
  };
}

describe("Web desktop updates hardening (D3, D6)", () => {
  it("D6: describeLastInstallFailure surfaces installer-timeout detail when present, while keeping exit code 4 fallback", () => {
    const withDetail = describeLastInstallFailure(
      baseState({
        notAppliedVersion: "2.0.0",
        lastInstallFailure: {
          version: "2.0.0",
          installerExitCode: null,
          folder: null,
          helperExitCode: 4,
          reason: "installer-timeout",
          detail: "installer timed out in an indeterminate state; reinstall manually",
        },
      }),
      "en",
    );
    expect(withDetail).toContain("installer timed out in an indeterminate state");

    const withoutDetail = describeLastInstallFailure(
      baseState({
        notAppliedVersion: "2.0.0",
        lastInstallFailure: {
          version: "2.0.0",
          installerExitCode: null,
          folder: null,
          helperExitCode: 4,
          reason: "installer-timeout",
        },
      }),
      "en",
    );
    expect(withoutDetail).toContain("update helper exit code 4");
  });

  it("says that another setup or uninstall ran when the installer stopped for it (exit 11)", () => {
    const state = baseState({ notAppliedVersion: "2.0.0", lastInstallFailure: { version: "2.0.0", installerExitCode: 11, folder: null, helperExitCode: 5, reason: "installer" } });
    expect(describeLastInstallFailure(state, "en")).toBe(
      "Update v2.0.0 did not install because another GOAT setup or uninstall was running or had just finished. Check for updates again.",
    );
    expect(describeLastInstallFailure(state, "de")).not.toContain("11");
  });

  it("D3: describeDesktopUpdateStatus offers install retry for retryable error_permission with downloadedVersion", () => {
    const summaryPerm = describeDesktopUpdateStatus(
      baseState({
        status: "error_permission",
        availableVersion: "2.0.0",
        downloadedVersion: "2.0.0",
        errorContext: "install",
        message: "Permission denied",
        canRetry: true,
      }),
      "en",
    );
    expect(summaryPerm.actionKind).toBe("install");
  });
});
