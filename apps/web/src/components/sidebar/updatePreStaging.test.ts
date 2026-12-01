import {
  ConnectionCatalogEntry,
  SshConnectionProfile,
  SshConnectionTarget,
} from "@goat/client-runtime/connection";
import { EnvironmentId, type ServerSelfUpdateCapability } from "@goat/contracts";
import * as Option from "effect/Option";
import { describe, expect, it, vi } from "vite-plus/test";

import {
  collectPreStageTargets,
  createUpdatePreStagingController,
  formatPreStageProgress,
  type PreStageCandidateMachine,
} from "./updatePreStaging";

const id = (value: string) => EnvironmentId.make(value);

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function candidate(
  envId: string,
  serverVersion: string,
  options: {
    readonly selfUpdate?: ServerSelfUpdateCapability;
    readonly staging?: boolean;
    readonly connected?: boolean;
    readonly hostedByThisApp?: boolean;
    readonly canMaintain?: boolean;
    readonly running?: boolean;
    readonly sshTarget?: PreStageCandidateMachine["sshTarget"];
    readonly entry?: PreStageCandidateMachine["entry"];
  } = {},
): PreStageCandidateMachine {
  return {
    environmentId: id(envId),
    label: envId,
    serverConfig: {
      environment: {
        environmentId: id(envId),
        label: envId,
        platform: { os: "linux", arch: "x64" },
        serverVersion,
        capabilities: {
          repositoryIdentity: true,
          ...(options.selfUpdate ? { serverSelfUpdate: options.selfUpdate } : {}),
          ...(options.staging === false ? {} : { serverUpdateStaging: true }),
        },
      },
    },
    connected: options.connected ?? true,
    hostedByThisApp: options.hostedByThisApp ?? false,
    canMaintain: options.canMaintain ?? true,
    updateState: options.running
      ? {
          status: "running",
          stage: "downloading",
          fromVersion: serverVersion,
          targetVersion: "0.0.51",
        }
      : { status: "idle" },
    ...(options.sshTarget === undefined ? {} : { sshTarget: options.sshTarget }),
    ...(options.entry === undefined ? {} : { entry: options.entry }),
  };
}

function penEntry(envId: string, meshId: string, nodeId: string): ConnectionCatalogEntry {
  const connectionId = `ssh:pen:${meshId}:${nodeId}`;
  return {
    environmentId: id(envId),
    target: new SshConnectionTarget({
      environmentId: id(envId),
      connectionId,
      label: envId,
    }),
    profile: Option.some(
      new SshConnectionProfile({
        environmentId: id(envId),
        connectionId,
        label: envId,
        target: {
          alias: `pen-${nodeId}`,
          hostname: `pen-${nodeId}`,
          username: "dev",
          port: 22,
        },
      }),
    ),
  } as unknown as ConnectionCatalogEntry;
}

describe("collectPreStageTargets", () => {
  it("includes eligible boot-service and SSH-managed hosts and filters ineligible ones", () => {
    const targets = collectPreStageTargets(
      [
        candidate("local-app", "0.0.50", { hostedByThisApp: true, selfUpdate: "desktop-managed" }),
        candidate("disconnected", "0.0.50", { connected: false }),
        candidate("already-current", "0.0.51"),
        candidate("no-perm", "0.0.50", { canMaintain: false }),
        candidate("already-updating", "0.0.50", { running: true }),
        candidate("desktop-remote", "0.0.50", { selfUpdate: "desktop-managed" }),
        candidate("nightly-host", "0.0.50-nightly.20261001.1"),
        candidate("no-staging-cap", "0.0.50", { staging: false }),
        candidate("boot-host", "0.0.50", { selfUpdate: "boot-service" }),
        candidate("ssh-host", "0.0.50"),
      ],
      "0.0.51",
    );

    expect(targets.map((target) => target.environmentId)).toEqual([
      id("boot-host"),
      id("ssh-host"),
    ]);
    expect(targets.every((target) => target.targetVersion === "0.0.51")).toBe(true);
  });

  it("deduplicates by environmentId, Pen nodeId / pen-<nodeId> alias, and canonical SSH target", () => {
    const meshId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const nodeId = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const targets = collectPreStageTargets(
      [
        candidate("env-dup", "0.0.50"),
        candidate("env-dup", "0.0.50"),
        candidate("pen-discovered", "0.0.50", {
          entry: penEntry("pen-discovered", meshId, nodeId),
        }),
        candidate("pen-manual-alias", "0.0.50", {
          sshTarget: { alias: `pen-${nodeId}`, hostname: "10.0.0.5", username: "jun", port: 22 },
        }),
        candidate("ssh-primary", "0.0.50", {
          sshTarget: { alias: "box-a", hostname: "box.tailnet.ts.net", username: "Jun", port: 22 },
        }),
        candidate("ssh-alias-dup", "0.0.50", {
          sshTarget: { alias: "box-b", hostname: "BOX.TAILNET.TS.NET", username: "jun", port: 22 },
        }),
        candidate("ssh-diff-port", "0.0.50", {
          sshTarget: {
            alias: "box-c",
            hostname: "box.tailnet.ts.net",
            username: "jun",
            port: 2222,
          },
        }),
        candidate("ssh-null-user-a", "0.0.50", {
          sshTarget: {
            alias: "null-a",
            hostname: "null-box.tailnet.ts.net",
            username: null,
            port: null,
          },
        }),
        candidate("ssh-null-user-b", "0.0.50", {
          sshTarget: {
            alias: "null-b",
            hostname: "null-box.tailnet.ts.net",
            username: null,
            port: 22,
          },
        }),
      ],
      "0.0.51",
    );

    expect(targets.map((target) => target.environmentId)).toEqual([
      id("env-dup"),
      id("pen-discovered"),
      id("ssh-primary"),
      id("ssh-diff-port"),
      id("ssh-null-user-a"),
    ]);
  });
});

describe("formatPreStageProgress", () => {
  it("returns null when absent or zero hosts and formats singular/plural progress", () => {
    expect(formatPreStageProgress(null)).toBeNull();
    expect(
      formatPreStageProgress({ version: "0.0.51", total: 0, prepared: 0, failed: 0, inFlight: 0 }),
    ).toBeNull();
    expect(
      formatPreStageProgress({ version: "0.0.51", total: 1, prepared: 0, failed: 0, inFlight: 1 }),
    ).toBe("0/1 host prepared");
    expect(
      formatPreStageProgress({
        version: "0.0.51",
        total: 20,
        prepared: 12,
        failed: 1,
        inFlight: 7,
      }),
    ).toBe("12/20 hosts prepared");
    expect(
      formatPreStageProgress({
        version: "0.0.51",
        total: 20,
        prepared: 20,
        failed: 0,
        inFlight: 0,
      }),
    ).toBe("20/20 hosts prepared");
    expect(
      formatPreStageProgress({
        version: "0.0.51",
        total: 3,
        prepared: 1,
        failed: 2,
        inFlight: 0,
      }),
    ).toBe("1/3 hosts prepared (2 failed)");
  });
});

describe("createUpdatePreStagingController", () => {
  it("fans out parallel pre-staging, avoids re-triggering attempted hosts, handles failures, and stages newly connected hosts", async () => {
    const gates = new Map<string, ReturnType<typeof deferred<boolean>>>();
    const calls: Array<{ environmentId: EnvironmentId; targetVersion: string }> = [];
    const stage = vi.fn(
      (input: { readonly environmentId: EnvironmentId; readonly targetVersion: string }) => {
        calls.push(input);
        const gate = deferred<boolean>();
        gates.set(input.environmentId, gate);
        return gate.promise;
      },
    );
    const controller = createUpdatePreStagingController({ stage });

    const initialTargets = collectPreStageTargets(
      [candidate("host-1", "0.0.50"), candidate("host-2", "0.0.50"), candidate("host-3", "0.0.50")],
      "0.0.51",
    );

    controller.reconcile("0.0.51", initialTargets);
    expect(calls.map((call) => call.environmentId)).toEqual([
      id("host-1"),
      id("host-2"),
      id("host-3"),
    ]);
    expect(controller.getProgress()).toEqual({
      version: "0.0.51",
      total: 3,
      prepared: 0,
      failed: 0,
      inFlight: 3,
    });

    // Reconciling again with the same hosts does not duplicate requests.
    controller.reconcile("0.0.51", initialTargets);
    expect(calls).toHaveLength(3);

    // Resolve host-1 success, host-2 false, host-3 rejection.
    gates.get(id("host-1"))!.resolve(true);
    gates.get(id("host-2"))!.resolve(false);
    gates.get(id("host-3"))!.reject(new Error("offline"));
    await vi.waitFor(() =>
      expect(controller.getProgress()).toEqual({
        version: "0.0.51",
        total: 3,
        prepared: 1,
        failed: 2,
        inFlight: 0,
      }),
    );

    expect(controller.isPrepared(id("host-1"), "0.0.51")).toBe(true);
    expect(controller.isPrepared(id("host-2"), "0.0.51")).toBe(false);
    expect(controller.isPrepared(id("host-3"), "0.0.51")).toBe(false);
    expect(controller.isPrepared(id("host-1"), "0.0.52")).toBe(false);

    // Reconciling with a newly connected host stages only the new host (not failed ones).
    const withFourth = collectPreStageTargets(
      [
        candidate("host-1", "0.0.50"),
        candidate("host-2", "0.0.50"),
        candidate("host-3", "0.0.50"),
        candidate("host-4", "0.0.50"),
      ],
      "0.0.51",
    );
    controller.reconcile("0.0.51", withFourth);
    expect(calls.map((call) => call.environmentId)).toEqual([
      id("host-1"),
      id("host-2"),
      id("host-3"),
      id("host-4"),
    ]);
    gates.get(id("host-4"))!.resolve(true);
    await vi.waitFor(() =>
      expect(controller.getProgress()).toEqual({
        version: "0.0.51",
        total: 4,
        prepared: 2,
        failed: 2,
        inFlight: 0,
      }),
    );
    expect(controller.isPrepared(id("host-4"), "0.0.51")).toBe(true);
  });

  it("ignores stale completions when a newer downloaded version replaces an older one", async () => {
    const firstGate = deferred<boolean>();
    const secondGate = deferred<boolean>();
    let count = 0;
    const controller = createUpdatePreStagingController({
      stage: () => (++count === 1 ? firstGate.promise : secondGate.promise),
    });

    const host = candidate("host-1", "0.0.50");
    controller.reconcile("0.0.51", collectPreStageTargets([host], "0.0.51"));
    controller.reconcile("0.0.52", collectPreStageTargets([host], "0.0.52"));

    // Settling the superseded version must not corrupt 0.0.52.
    firstGate.resolve(true);
    await Promise.resolve();
    expect(controller.getProgress()).toEqual({
      version: "0.0.52",
      total: 1,
      prepared: 0,
      failed: 0,
      inFlight: 1,
    });
    expect(controller.isPrepared(id("host-1"), "0.0.52")).toBe(false);

    secondGate.resolve(true);
    await vi.waitFor(() =>
      expect(controller.getProgress()).toEqual({
        version: "0.0.52",
        total: 1,
        prepared: 1,
        failed: 0,
        inFlight: 0,
      }),
    );
    expect(controller.isPrepared(id("host-1"), "0.0.52")).toBe(true);
  });

  it("lets callers await an in-flight pre-stage for an environment before explicit activation", async () => {
    const gate = deferred<boolean>();
    const controller = createUpdatePreStagingController({
      stage: () => gate.promise,
    });

    controller.reconcile(
      "0.0.51",
      collectPreStageTargets([candidate("host-1", "0.0.50")], "0.0.51"),
    );

    // Unrelated environment or version resolves immediately.
    await expect(controller.waitForInFlight(id("host-other"), "0.0.51")).resolves.toBeUndefined();
    await expect(controller.waitForInFlight(id("host-1"), "0.0.52")).resolves.toBeUndefined();

    let waited = false;
    const waitPromise = controller.waitForInFlight(id("host-1"), "0.0.51").then(() => {
      waited = true;
    });
    await Promise.resolve();
    expect(waited).toBe(false);

    gate.resolve(true);
    await waitPromise;
    expect(waited).toBe(true);
    expect(controller.isPrepared(id("host-1"), "0.0.51")).toBe(true);
  });
});
