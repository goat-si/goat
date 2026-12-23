import {
  EnvironmentId,
  ProviderInstanceId,
  type ChildReadyProof,
  type HostStatusEntry,
  type OpenCodexChildBootstrapStatus,
  type OpenCodexChildSetup,
} from "@goat2/contracts";
import { describe, expect, it } from "vitest";

import { presentChildSetup } from "./hubDevices.ts";

function host(
  alias: string,
  opencodexChild?: OpenCodexChildBootstrapStatus,
  opencodexChildOptIn?: boolean,
): HostStatusEntry {
  return {
    host: alias,
    reachability: "ok",
    ...(opencodexChild === undefined ? {} : { opencodexChild }),
    ...(opencodexChildOptIn === undefined ? {} : { opencodexChildOptIn }),
  };
}

describe("presentChildSetup", () => {
  it("names the reason and keeps the Home's message for each unfinished state", () => {
    expect(presentChildSetup({ state: "running", checkedAt: 1 })).toMatchObject({
      state: "running",
      tone: "progress",
      label: "Setting up as OpenCodex Child",
      detail: null,
      checkedAt: 1,
    });
    expect(
      presentChildSetup({
        state: "blocked",
        reason: "npm_missing",
        message: "npm is not on the machine's PATH.",
        checkedAt: 2,
      }),
    ).toMatchObject({
      tone: "destructive",
      label: "OpenCodex Child setup blocked: npm missing",
      detail: "npm is not on the machine's PATH.",
    });
    expect(
      presentChildSetup({ state: "degraded", message: "Parity P5 failed.", checkedAt: 3 }),
    ).toMatchObject({ tone: "warning", label: "OpenCodex Child degraded" });
  });

  it("says nothing once the machine is a Child or when an older Home sent no status", () => {
    expect(presentChildSetup({ state: "child", checkedAt: 1 })).toBeNull();
    expect(presentChildSetup(undefined)).toBeNull();
  });

  it("labels a timed-out setup step with its retry guidance instead of an undefined reason", () => {
    const setup = presentChildSetup({
      state: "blocked",
      reason: "setup_step_timeout",
      checkedAt: 1,
    });
    expect(setup?.label).toBe(
      "OpenCodex Child setup blocked: A setup step timed out. Retry setup.",
    );
    expect(setup?.label).not.toContain("undefined");
  });

  it("explains that GOAT installs its runtime before retrying Child setup", () => {
    expect(
      presentChildSetup({
        state: "blocked",
        reason: "goat_runtime_missing",
        message: "GOAT's runtime is not available there. Finish SSH setup and retry.",
        checkedAt: 2,
      }),
    ).toMatchObject({
      state: "blocked",
      tone: "destructive",
      label:
        "OpenCodex Child setup blocked: GOAT isn't installed there yet; GOAT installs it first, then retries",
      detail: "GOAT's runtime is not available there. Finish SSH setup and retry.",
    });
  });
});

function childSetupFixture(overrides: Partial<OpenCodexChildSetup> = {}): OpenCodexChildSetup {
  return {
    version: 1,
    operationId: "setup-1",
    destinationEnvironmentId: EnvironmentId.make("test-child-env"),
    homeEnvironmentId: EnvironmentId.make("test-home-env"),
    instanceId: ProviderInstanceId.make("child-codex"),
    revision: { epoch: "test-epoch", sequence: 1 },
    steps: [],
    readiness: "linked",
    attribution: "home_zero_local_accounts",
    nextAction: "retry",
    ...overrides,
  };
}

function childProofFixture(overrides: Partial<ChildReadyProof> = {}): ChildReadyProof {
  const setup = childSetupFixture();
  return {
    version: 1,
    operationId: setup.operationId,
    destinationEnvironmentId: setup.destinationEnvironmentId,
    homeEnvironmentId: setup.homeEnvironmentId,
    instanceId: setup.instanceId,
    configFingerprint: "config-1",
    executablePath: "/test/bin/codex",
    executableVersion: "test-version",
    linkId: "test-link",
    listenerInstanceId: "test-listener",
    linkConnectionGeneration: "test-generation",
    settingsDigest: "settings-1",
    catalogDigest: "catalog-1",
    model: "home-model",
    completedAt: 0,
    expiresAt: 86_400_000,
    attribution: "home_zero_local_accounts",
    localAccountsDigest: "empty-local-accounts",
    ...overrides,
  };
}

const readySetup = (overrides: Partial<OpenCodexChildSetup> = {}) =>
  childSetupFixture({
    readiness: "ready",
    nextAction: "none",
    steps: [{ step: "inference_verified", state: "succeeded" }],
    proof: childProofFixture(),
    ...overrides,
  });

describe("Hub Child readiness", () => {
  const child = (status: OpenCodexChildBootstrapStatus) => presentChildSetup(status);
  
  it("says nothing about a linked Child, whether its proof makes it Ready or not", () => {
    expect(presentChildSetup({ state: "child", checkedAt: 1, setup: readySetup() })).toBeNull();
    expect(presentChildSetup({ state: "child", checkedAt: 1, setup: childSetupFixture() })).toBeNull();
  });

  it.each(["pending", "running", "failed"] as const)(
    "withholds Ready when a reported step is %s beside an older proof",
    (state) => {
      expect(
        child({
          state: "degraded",
          checkedAt: 1,
          setup: readySetup({ steps: [{ step: "inference_verified", state }] }),
        }),
      ).toMatchObject({ proof: null });
    },
  );

  it("names the running step and keeps pending steps pending", () => {
    expect(
      child({
        state: "degraded",
        checkedAt: 1,
        setup: childSetupFixture({
          readiness: "verifying",
          nextAction: "none",
          steps: [
            { step: "codex_installed", state: "succeeded" },
            { step: "instance_routed", state: "running" },
            { step: "inference_verified", state: "pending" },
          ],
        }),
      }),
    ).toMatchObject({
      label: "Route Codex through Home…",
      tone: "progress",
      steps: [
        { label: "Install Codex", outcome: "succeeded" },
        { label: "Route Codex through Home", outcome: "running" },
        { label: "Verify a request through Home", outcome: "pending" },
      ],
    });
  });

  it("names the failed step and keeps the server's recovery action", () => {
    expect(
      child({
        state: "degraded",
        checkedAt: 1,
        setup: childSetupFixture({
          readiness: "invalid",
          nextAction: "review_settings",
          steps: [
            { step: "codex_installed", state: "succeeded" },
            { step: "instance_routed", state: "failed" },
          ],
          failure: {
            code: "stale_configuration",
            step: "instance_routed",
            message: "The instance changed. Review settings.",
            retryable: false,
          },
        }),
      }),
    ).toMatchObject({
      tone: "destructive",
      detail: "The instance changed. Review settings.",
      nextAction: "review_settings",
      actionable: false,
    });
  });

  it("offers update guidance only for the server's typed remote_outdated refusal", () => {
    const refusal = {
      code: "remote_outdated" as const,
      step: "goat_available" as const,
      message: "Update GOAT on this Child, then continue setup.",
      retryable: false,
    };
    expect(
      child({
        state: "degraded",
        checkedAt: 1,
        nextAction: "update_goat",
        actionable: false,
        failure: refusal,
      }),
    ).toMatchObject({
      nextAction: "update_goat",
      actionable: false,
      detail: "Update GOAT on this Child, then continue setup.",
    });
    // Without the typed refusal, a bare update action is not evidence of an older GOAT.
    expect(child({ state: "degraded", checkedAt: 1, nextAction: "update_goat" })).toMatchObject({
      nextAction: "none",
      actionable: false,
    });
    expect(
      child({
        state: "degraded",
        checkedAt: 1,
        setup: childSetupFixture({ nextAction: "update_goat" }),
      }),
    ).toMatchObject({ nextAction: "update_goat", actionable: false });
  });

  it("lets nested setup supersede an older outer refusal and honors a non-actionable outer action", () => {
    expect(
      child({
        state: "degraded",
        checkedAt: 1,
        nextAction: "update_goat",
        actionable: false,
        failure: {
          code: "remote_outdated",
          step: "goat_available",
          message: "Old refusal.",
          retryable: false,
        },
        setup: childSetupFixture({
          nextAction: "retry",
          failure: {
            code: "probe_failed",
            step: "inference_verified",
            message: "Retry verification.",
            retryable: true,
          },
        }),
      }),
    ).toMatchObject({ nextAction: "retry", actionable: true, detail: "Retry verification." });
    expect(
      child({ state: "degraded", checkedAt: 1, nextAction: "continue_setup", actionable: false }),
    ).toMatchObject({ nextAction: "continue_setup", actionable: false });
    expect(
      child({ state: "degraded", checkedAt: 1, nextAction: "reconnect_home", actionable: true }),
    ).toMatchObject({ nextAction: "reconnect_home", actionable: true });
  });
});
