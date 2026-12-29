import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import * as Exit from "effect/Exit";
import { SshWorkspaceError, SshWorkspaceLaunchInput } from "./sshWorkspace.ts";

const launch = {
  sourceProjectId: "project",
  destination: {
    connectionId: "saved",
    expectedEnvironmentId: "remote",
    target: { alias: "buildbox", hostname: "host.test", username: "runner", port: 2222 },
  },
  title: "Work",
  modelSelection: { instanceId: "codex", model: "model" },
  runtimeMode: "approval-required",
  interactionMode: "default",
  initialMessage: { text: "Implement" },
};

describe("SSH workspace security and authority schemas", () => {
  it("requires source project, destination identity, and valid user modes", () => {
    for (const value of [
      { ...launch, sourceProjectId: "" },
      { ...launch, runtimeMode: "root" },
      { ...launch, interactionMode: "unknown" },
      { ...launch, destination: { ...launch.destination, expectedEnvironmentId: "" } },
    ])
      expect(Exit.isFailure(Schema.decodeUnknownExit(SshWorkspaceLaunchInput)(value))).toBe(true);
  });

  it("strips unauthorized cwd, operationId, secretOverride, callerRuntimeMode, and scripts overrides", () => {
    const decoded = Schema.decodeUnknownSync(SshWorkspaceLaunchInput)({
      ...launch,
      cwd: "/escape",
      operationId: "override",
      secretOverride: true,
      callerRuntimeMode: "full-access",
      scripts: [],
    });
    expect(decoded).toEqual(launch);
  });

  it("round-trips secret_candidate and launch_uncertain errors without leaking cause", () => {
    const codec = Schema.toCodecJson(SshWorkspaceError);
    for (const error of [
      new SshWorkspaceError({
        stage: "snapshot",
        code: "secret_candidate",
        fileNames: [".env"],
        operationId: "12345678",
      }),
      new SshWorkspaceError({
        stage: "launch",
        code: "launch_uncertain",
        host: "buildbox",
        operationId: "12345678",
      }),
    ]) {
      const encoded = Schema.encodeSync(codec)(error);
      expect(Schema.decodeSync(codec)(encoded)).toMatchObject({
        stage: error.stage,
        code: error.code,
        operationId: error.operationId,
      });
      expect(encoded).not.toContain("cause");
    }
  });
});
