import { ConnectionOnboarding } from "@goat2/client-runtime/connection";
import {
  createAtomCommandScheduler,
  createRuntimeCommand,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";

import { connectionAtomRuntime } from "./runtime";
import { requestMobilePeerConnection } from "./one-hop-demand-instance";

const onboardingScheduler = createAtomCommandScheduler();

export const connectPairingUrl = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:connection:connect-pairing-url",
  scheduler: onboardingScheduler,
  concurrency: {
    mode: "singleFlight",
    // The same link used for another machine needs its own expected-machine check.
    key: (input: { readonly pairingUrl: string; readonly expectedEnvironmentId?: EnvironmentId }) =>
      JSON.stringify([input.pairingUrl, input.expectedEnvironmentId ?? null]),
  },
  execute: (input: {
    readonly pairingUrl: string;
    readonly expectedEnvironmentId?: EnvironmentId;
    readonly preferRoute?: boolean;
  }) =>
    ConnectionOnboarding.ConnectionOnboarding.pipe(
      Effect.flatMap((onboarding) => onboarding.registerPairing(input)),
      // 1-hop: a just-connected machine is the user's pick, so it dials now whatever tab shows.
      Effect.tap((environmentId) => Effect.sync(() => requestMobilePeerConnection(environmentId))),
    ),
});

export const updateBearerConnection = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:connection:update-bearer",
  scheduler: onboardingScheduler,
  concurrency: {
    mode: "serial",
    key: (input: { readonly environmentId: EnvironmentId }) => input.environmentId,
  },
  execute: (input: {
    readonly environmentId: EnvironmentId;
    readonly label: string;
    readonly httpBaseUrl: string;
  }) =>
    ConnectionOnboarding.ConnectionOnboarding.pipe(
      Effect.flatMap((onboarding) => onboarding.updateBearer(input)),
    ),
});
