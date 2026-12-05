import { assert, describe, it } from "@effect/vitest";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as ServerSettings from "../serverSettings.ts";
import { database, fixture, serviceLayer } from "./ComputerUseCallReservations.testkit.ts";
import { foregroundGrant } from "./ComputerUseForeground.testkit.ts";

const withSettings = (cuaStrictInputGuards: boolean, cuaKeepCurrentSpace = false) =>
  Layer.mergeAll(
    serviceLayer,
    database,
    ServerSettings.ServerSettingsService.layerTest({
      enableCua: true,
      cuaDeniedApps: ["com.example.Blocked"],
      cuaStrictInputGuards,
      cuaKeepCurrentSpace,
    }),
  );
const FOREGROUND = { pid: 43, window_id: 8, dispatch: "foreground" };
const LAUNCH_DENIED = { bundle_id: "com.example.Blocked" };

describe("reservation admission follows the strict input guards setting", () => {
  it.effect(
    "without strict guards foreground and denied apps are admitted with a relaxed scope",
    () =>
      Effect.gen(function* () {
        const f = yield* fixture();
        const foreground = yield* f.reserve(f.b, FOREGROUND, "click");
        assert.equal(foreground.status, "admitted");
        if (foreground.status === "admitted")
          assert.equal(foreground.permissions?.strictInputGuards, false);
        assert.equal((yield* f.reserve(f.b, LAUNCH_DENIED, "launch_app")).status, "admitted");
      }).pipe(Effect.provide(withSettings(false))),
  );

  it.effect("Mac Space protection requires a capable proxy even with relaxed input guards", () =>
    Effect.gen(function* () {
      const f = yield* fixture();
      const call = {
        action: "reserve",
        controlId: f.second.controlId,
        connectionId: "driver:1",
        callId: "space",
        interruptions: 0,
        idleEpoch: 0,
        name: "bring_to_front",
        args: { pid: 43, window_id: 8 },
      } as const;
      assert.deepEqual(yield* f.leases.callReservation(f.b, call), {
        status: "refused",
        detail: "space_switch_blocked",
      });
      const admitted = yield* f.leases.callReservation(f.b, { ...call, supportsSpaceCheck: true });
      assert.equal(admitted.status, "admitted");
      if (admitted.status !== "admitted" || admitted.reservationId === null) return assert.fail();
      assert.isTrue(admitted.permissions?.checkCurrentSpace);
      assert.isFalse(admitted.permissions?.strictInputGuards);
      const confirmed = yield* f.leases.callReservation(f.b, {
        action: "validate",
        controlId: call.controlId,
        connectionId: call.connectionId,
        reservationId: admitted.reservationId,
      });
      assert.isTrue(confirmed.status === "admitted" && confirmed.permissions?.checkCurrentSpace);
    }).pipe(
      Effect.provide(withSettings(false, true)),
      Effect.provideService(HostProcess.Platform, "darwin"),
    ),
  );

  it.effect("with strict guards the same calls are refused before admission", () =>
    Effect.gen(function* () {
      const f = yield* fixture();
      assert.deepEqual(yield* f.reserve(f.b, FOREGROUND, "click"), {
        status: "refused",
        detail: "foreground_not_approved",
      });
      // Granted foreground, the launch reaches the denied-apps check.
      const focus = yield* foregroundGrant(f.b, "handoff:strict-denied");
      assert.deepInclude(
        yield* f.reserve(f.b, LAUNCH_DENIED, "launch_app", "driver:1", 0, focus.handoffId),
        { status: "refused", detail: "app_not_allowed" },
      );
    }).pipe(Effect.provide(withSettings(true))),
  );
});
