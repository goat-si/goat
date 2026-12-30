import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  DesktopSshPreparationProgressSchema,
  DesktopUpdateStateSchema,
} from "./ipc.ts";

const decodeDesktopUpdateState = Schema.decodeUnknownSync(DesktopUpdateStateSchema);

describe("Desktop IPC compatibility and state-machine invariants", () => {
  it("decodes update state from a desktop that predates automatic updates", () => {
    const legacy = {
      enabled: true,
      status: "idle",
      channel: "nightly",
      currentVersion: "0.0.45-nightly.20261011.3",
      hostArch: "arm64",
      appArch: "arm64",
      runningUnderArm64Translation: false,
      availableVersion: null,
      downloadedVersion: null,
      releaseNotes: [],
      downloadPercent: null,
      checkedAt: null,
      message: null,
      errorContext: null,
      canRetry: false,
      omittedReleaseCount: 0,
    };
    const state = decodeDesktopUpdateState(legacy);
    expect(state.installPolicy).toBe("restart-when-idle");
    expect(state.pendingUpdate).toBeNull();
    expect(state.recoveryStatus).toBeNull();
  });

  it("rejects inconsistent SSH preparation progress state transitions", () => {
    const active = {
      operationId: "operation-1",
      phase: "uploading",
      hostAnswered: true,
      remainingMs: 899_000,
    };
    const ready = {
      operationId: "operation-1",
      phase: null,
      hostAnswered: true,
      remainingMs: 0,
      outcome: "ready",
      attachmentId: "attachment-1",
      runtimeStatus: {
        host: "fixture-vps",
        state: "ready",
        runtimeVersion: null,
        requestedVersion: "1.0.0",
      },
    };
    const decode = Schema.decodeUnknownSync(DesktopSshPreparationProgressSchema);
    expect(decode(active)).toEqual(active);
    expect(decode(ready)).toEqual(ready);
    for (const invalid of [
      { ...active, phase: "downloading" },
      { ...active, remainingMs: -1 },
      { ...active, outcome: "ready" },
      { ...active, phase: null },
      { ...ready, attachmentId: undefined },
      { ...ready, runtimeStatus: undefined },
      { ...ready, runtimeStatus: { ...ready.runtimeStatus, state: "stopped" } },
    ]) {
      expect(() => decode(invalid)).toThrow();
    }
  });
});
