import { describe, expect, it } from "vitest";
import type { DesktopUpdateState } from "../../../../env.d.ts";
import { webT } from "../../../../i18n/index.ts";
import { describeDesktopAppRow } from "./DesktopAppRow.tsx";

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

describe("DesktopAppRow hardening (D3)", () => {
  it("offers install Retry for retryable error_permission and error_retryable staging failures", () => {
    const t = (key: Parameters<typeof webT>[0], vars?: Parameters<typeof webT>[1]) => webT(key, vars, "en");
    const perm = describeDesktopAppRow(
      baseState({
        status: "error_permission",
        availableVersion: "2.0.0",
        downloadedVersion: "2.0.0",
        errorContext: "install",
        message: "Permission denied",
        canRetry: true,
      }),
      t,
    );
    expect(perm.action?.kind).toBe("install");

    const retryable = describeDesktopAppRow(
      baseState({
        status: "error_retryable",
        availableVersion: "2.0.0",
        downloadedVersion: "2.0.0",
        errorContext: "install",
        message: "Staging failed",
        canRetry: true,
      }),
      t,
    );
    expect(retryable.action?.kind).toBe("install");
  });
});
