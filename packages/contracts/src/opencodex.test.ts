import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { EnvironmentId } from "./baseSchemas.ts";
import { HostStatusMetrics } from "./hostStatus.ts";
import { OpenCodexChildBootstrapStatus, OpenCodexInventorySnapshot } from "./opencodex.ts";
import {
  CHILD_READY_PROOF_TTL_MS,
  childReadyProofIsCurrent,
  decodeChildReadyConnectionInput,
  decodeChildReadyPrepareInput,
  decodeChildReadyResult,
} from "./opencodexChildReady.ts";

const decodeInventory = Schema.decodeUnknownSync(OpenCodexInventorySnapshot);
const decodeOptional = Schema.decodeUnknownSync(
  Schema.Struct({ opencodex: HostStatusMetrics.fields.opencodex }),
);
const decodeBootstrap = Schema.decodeUnknownSync(OpenCodexChildBootstrapStatus);

const proof = {
  version: 1,
  operationId: "op-1",
  destinationEnvironmentId: "child",
  homeEnvironmentId: "home",
  instanceId: "goat_ocx_0123456789abcdef01234567",
  configFingerprint: "config",
  executablePath: "/fixture/codex",
  executableVersion: "0.156.1",
  linkId: "link-1",
  listenerInstanceId: "listener-1",
  linkConnectionGeneration: "connection-1",
  settingsDigest: "settings",
  catalogDigest: "catalog",
  model: "fixture-model",
  completedAt: 1_000,
  expiresAt: 1_000 + CHILD_READY_PROOF_TTL_MS,
  attribution: "home_zero_local_accounts",
  localAccountsDigest: "zero",
};

const childSetup = (p: Record<string, unknown> | undefined) => ({
  version: 1,
  operationId: "op-1",
  destinationEnvironmentId: "child",
  homeEnvironmentId: "home",
  instanceId: "goat_ocx_0123456789abcdef01234567",
  revision: { epoch: "e", sequence: 3 },
  steps: [{ step: "inference_verified", state: "succeeded" }],
  readiness: "ready",
  attribution: "home_zero_local_accounts",
  nextAction: "none",
  ...(p === undefined ? {} : { proof: p }),
});

it("drops private CLI secrets from inventory and drops unknown future OpenCodex telemetry/setup versions", () => {
  expect(
    decodeOptional({ opencodex: { installed: true, ownership: "future-ownership" } }).opencodex,
  ).toBeUndefined();
  const inventory = decodeInventory({
    installed: true,
    ownership: "adopted",
    binaries: [{ path: "/fixture/ocx", version: "2.89.0" }],
    service: { available: true, installed: true, running: true, backend: "launchd", token: "secret" },
    runtime: {
      healthy: true,
      ready: true,
      port: 10100,
      protocol: 1,
      minimumClientProtocol: 1,
      features: ["quota-pool/1"],
      token: "secret",
    },
    link: { role: "home", available: true, links: [], childSettingsApplied: false },
    apiKey: "secret",
  });
  expect(JSON.stringify(inventory)).not.toContain("secret");

  const ready = decodeBootstrap({ state: "child", checkedAt: 1, setup: childSetup(proof) });
  expect(ready.setup?.proof && childReadyProofIsCurrent(ready.setup.proof, 2_000)).toBe(true);
  expect(
    ready.setup?.proof &&
      childReadyProofIsCurrent(ready.setup.proof, 1_000 + CHILD_READY_PROOF_TTL_MS),
  ).toBe(false);
  expect(
    decodeBootstrap({
      state: "child",
      checkedAt: 1,
      version: "2.92.0",
      setup: { ...childSetup(proof), version: 2 },
    }),
  ).toEqual({ state: "child", checkedAt: 1, version: "2.92.0" });
});

it.effect("rejects unknown or connection Child prepare actions and untyped device results", () =>
  Effect.gen(function* () {
    const address = {
      destinationEnvironmentId: EnvironmentId.make("child"),
      homeEnvironmentId: EnvironmentId.make("home"),
      operationId: "op-1",
    };
    const connection = { kind: "disconnect", expectedLinkId: "link-1" };
    for (const input of [
      { ...address, action: "installEverything" },
      { ...address, action: "opencodexConnection", opencodexConnection: connection },
      { ...address, action: "installOpenCodex", opencodexConnection: connection },
    ])
      expect((yield* Effect.result(decodeChildReadyPrepareInput(input)))._tag).toBe("Failure");
    expect(
      (yield* Effect.result(decodeChildReadyResult({ kind: "device", ...address, healthy: true })))
        ._tag,
    ).toBe("Failure");
    expect(
      yield* decodeChildReadyConnectionInput({ ...address, opencodexConnection: connection }),
    ).toEqual({ ...address, opencodexConnection: connection });
  }),
);
