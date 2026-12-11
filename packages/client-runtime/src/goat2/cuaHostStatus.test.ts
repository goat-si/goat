import { EnvironmentId, WS_METHODS, type CuaHostStatus } from "@goat2/contracts";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import { describe, expect, it } from "vite-plus/test";

import { computerUseReadinessSteps } from "../computerUse/readinessSteps.ts";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

const PANES = {
  accessibility: { url: "x-apple.systempreferences:accessibility", name: "Accessibility" },
  screenRecording: { url: "x-apple.systempreferences:screen", name: "Screen Recording" },
};

function permissions(overrides: Partial<ComputerUsePermissions>): ComputerUsePermissions {
  return {
    platform: "macos",
    state: "ready",
    accessibility: "granted",
    screenRecording: "granted",
    nextStep: null,
    panes: PANES,
    checkedAt: 1_700_000_000_000,
    enabled: true,
    ...overrides,
  } as ComputerUsePermissions;
}

function checkComputerUse(answer: ComputerUsePermissions): Promise<CuaHostStatus> {
  return Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const host = makeHostDouble({
          command: (frame) =>
            frame.type === "computer_use_permissions"
              ? { type: "command_result", ok: true, value: { computerUsePermissions: answer } }
              : { type: "command_result", ok: true },
        });
        const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
          recordIdentity: false,
          subscribeProvidersOnConnect: false,
        });
        yield* session.ready;
        return yield* session.client[WS_METHODS.serverCheckComputerUse]({});
      }),
    ),
  );
}

const stepsFor = (status: CuaHostStatus) =>
  computerUseReadinessSteps({
    readiness: status.readiness,
    platform: status.platform,
    tools: status.tools,
    failure: status.failure,
    display: status.display,
  });

const stepState = (status: CuaHostStatus, id: string) =>
  stepsFor(status).steps.find((step) => step.id === id)?.state;

describe("GOAT 2 computer use host status readiness", () => {
  it("shows a ready Mac host as rechecking before the next agent, not as needing attention", async () => {
    const status = await checkComputerUse(permissions({ platform: "macos" }));
    expect(status).toMatchObject({ platform: "darwin", running: true, tools: "available" });
    expect(status.readiness).toMatchObject({
      grants: { accessibility: "granted", screenCapture: "granted" },
      helper: "unauthenticated",
      capture: "pending",
      tree: "unavailable",
      input: "unavailable",
      blockers: [],
    });
    const result = stepsFor(status);
    expect(result.ready).toBe(false);
    expect(result.rechecksWithNextTurn).toBe(true);
    expect(stepState(status, "grants")).toBe("ok");
    for (const id of ["helper", "capture"]) expect(stepState(status, id)).toBe("pending");
    expect(result.steps.some((step) => step.state === "blocked" || step.state === "unsupported")).toBe(false);
  });

  it.each([
    ["macos", "darwin"],
    ["linux", "linux"],
    ["windows", "win32"],
  ] as const)("claims no capture, tree or helper proof a ready %s host did not report", async (platform, v1Platform) => {
    const status = await checkComputerUse(permissions({ platform }));
    expect(status.platform).toBe(v1Platform);
    const result = stepsFor(status);
    expect(result.ready).toBe(false);
    for (const id of ["helper", "capture"]) {
      expect(stepState(status, id)).not.toBe("ok");
      expect(stepState(status, id)).not.toBe("unsupported");
    }
  });

  it("keeps a grant the host could not determine unchecked on a ready host", async () => {
    const status = await checkComputerUse(
      permissions({ platform: "linux", accessibility: "granted", screenRecording: "unknown" }),
    );
    expect(status.readiness?.grants).toEqual({ accessibility: "granted", screenCapture: "unknown" });
    expect(stepState(status, "grants")).toBe("unknown");
  });

  it("is not ready when the host has computer use turned off", async () => {
    const status = await checkComputerUse(permissions({ enabled: false }));
    expect(status.tools).toBe("off");
    expect(stepsFor(status).ready).toBe(false);
    expect(stepState(status, "tools")).toBe("blocked");
  });

  it("blocks the grants step on a missing permission and claims no unproven step", async () => {
    const nextStep = "Allow Screen Recording for GOAT in System Settings. Then check again.";
    const status = await checkComputerUse(
      permissions({
        state: "permission_missing",
        accessibility: "granted",
        screenRecording: "missing",
        nextStep,
      }),
    );
    expect(status.readiness).toMatchObject({
      grants: { accessibility: "granted", screenCapture: "denied" },
      helper: "unauthenticated",
      capture: "unavailable",
      tree: "unavailable",
      input: "unavailable",
      blockers: [],
    });
    const result = stepsFor(status);
    expect(result.ready).toBe(false);
    const grants = result.steps.find((step) => step.id === "grants");
    expect(grants?.state).toBe("blocked");
    expect(grants?.detail).toContain(nextStep);
    expect(stepState(status, "capture")).not.toBe("ok");
    expect(stepState(status, "capture")).not.toBe("unsupported");
    expect(status.failure).toBe(nextStep);
  });

  it.each(["identity_unverified", "helper_unreachable"] as const)(
    "shows the helper step as not confirmed when the host reports %s",
    async (state) => {
      const status = await checkComputerUse(
        permissions({
          state,
          accessibility: "unknown",
          screenRecording: "unknown",
          nextStep: "Helper did not answer. Quit and reopen GOAT, then check again.",
        }),
      );
      expect(status.readiness).toMatchObject({
        grants: { accessibility: "unknown", screenCapture: "unknown" },
        helper: "unauthenticated",
      });
      const result = stepsFor(status);
      expect(result.ready).toBe(false);
      expect(stepState(status, "grants")).toBe("unknown");
      expect(stepState(status, "helper")).toBe("blocked");
      for (const step of result.steps) expect(step.state).not.toBe("ok");
    },
  );

  it("is not ready when the driver is unavailable even with both grants given", async () => {
    const status = await checkComputerUse(
      permissions({
        platform: "windows",
        state: "driver_unavailable",
        nextStep: "Unlock the Windows screen or dismiss the Windows security prompt, then check again.",
      }),
    );
    expect(status.readiness?.grants).toEqual({ accessibility: "granted", screenCapture: "granted" });
    const result = stepsFor(status);
    expect(result.ready).toBe(false);
    expect(result.startsWithNextTurn).toBe(false);
    expect(stepState(status, "capture")).not.toBe("ok");
  });
});

