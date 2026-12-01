// @effect-diagnostics nodeBuiltinImport:off -- QR pairing generates random invite secrets.
import * as NodeCrypto from "node:crypto";

import { AuthOrchestrationReadScope, type AuthEnvironmentScope } from "@goat/contracts";
import {
  encodePairQr,
  pairingCode,
  serviceInviteId,
  servicePsk,
} from "@goat/pen-protocol/client/pairing";
import { decodeKey32, encodeKey32 } from "@goat/pen-protocol/service";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";

import type { PenPairingConnection } from "../auth/connectionContext.ts";
import { PEN_SERVICE_NAME } from "./penHandshake.ts";
import {
  cleanLabel,
  PAIR_INVITE_TTL,
  PAIR_RESULT_HOLD,
  PenPhoneError,
  safeEqual,
  type EnrollPenClientResult,
  type MintedPairInvite,
  type PairResultResponse,
  type PenPhoneClientPrincipalKind,
  type SubmitPairResponse,
} from "./penPhoneClients.ts";
import type { PenRegistration } from "./PenRegistrar.ts";

export type PairSettledOutcome =
  | {
      readonly status: 200;
      readonly deviceId: string;
      readonly environmentId: string;
      readonly label: string;
    }
  | { readonly status: 409; readonly reason: string };

export interface PendingPairInvite {
  readonly id: string;
  readonly expiresAtMs: number;
  submission?: {
    readonly noisePub: string;
    readonly sas: string;
    readonly code: string;
    readonly label: string;
    readonly replacesDeviceId?: string;
  };
  outcome?: PairSettledOutcome;
  readonly settled: Deferred.Deferred<PairSettledOutcome>;
}

export interface PairLiveView {
  readonly generation: number;
  readonly meshId: string;
  readonly nodeId: string;
  readonly serverNoisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly registration: PenRegistration;
}

export const settlePairInvite = Effect.fn("PenPhoneRuntime.settleInvite")(function* (
  invite: PendingPairInvite | undefined,
  outcome: PairSettledOutcome,
) {
  if (invite === undefined || invite.outcome !== undefined) return;
  invite.outcome = outcome;
  yield* Deferred.succeed(invite.settled, outcome);
});

export const makePenPhonePairing = (deps: {
  readonly getLive: Effect.Effect<PairLiveView | undefined>;
  readonly inviteRef: Ref.Ref<PendingPairInvite | undefined>;
  readonly resolveEnvironmentInfo: Effect.Effect<{
    readonly environmentId: string;
    readonly label: string;
  }>;
  readonly enrollClient: (input: {
    readonly noisePub: string;
    readonly label?: string;
    readonly replacesDeviceId?: string;
    readonly scopes: ReadonlyArray<AuthEnvironmentScope>;
    readonly principalKind: PenPhoneClientPrincipalKind;
    readonly canReplace?: boolean;
  }) => Effect.Effect<EnrollPenClientResult, PenPhoneError>;
  readonly onPairResultArmed?: Effect.Effect<void>;
}) => {
  const mintPairInvite = Effect.fn("PenPhoneRuntime.mintPairInvite")(function* (): Effect.fn.Return<
    MintedPairInvite,
    PenPhoneError
  > {
    const live = yield* deps.getLive;
    if (live === undefined || live.registration.setInvite === undefined) {
      return yield* new PenPhoneError({
        code: "unavailable",
        message: "Pen phone service is not active on this server.",
      });
    }
    const serverNoisePubBytes = decodeKey32(live.serverNoisePub);
    if (serverNoisePubBytes === null) {
      return yield* new PenPhoneError({
        code: "unavailable",
        message: "Server Noise key is invalid.",
      });
    }
    const secret = NodeCrypto.randomBytes(32);
    const inviteId = serviceInviteId(secret);
    const psk = servicePsk(secret, live.nodeId, serverNoisePubBytes, PEN_SERVICE_NAME);
    const nowMs = yield* Clock.currentTimeMillis;
    const expiresAtMs = nowMs + Duration.toMillis(PAIR_INVITE_TTL);
    const expiresAtSeconds = Math.floor(expiresAtMs / 1000);
    const qrRelays = live.relays.slice(0, 2);
    const qrBytes = yield* Effect.try({
      try: () =>
        encodePairQr({
          nodeId: live.nodeId,
          serverNoisePub: serverNoisePubBytes,
          secret,
          expiresAt: expiresAtSeconds,
          relays: qrRelays,
        }),
      catch: (error) =>
        new PenPhoneError({
          code: "unavailable",
          message: `Could not encode pairing QR: ${error instanceof Error ? error.message : String(error)}`,
        }),
    });
    const pairUrl = `goat://pair?pen=${Buffer.from(qrBytes).toString("base64url")}`;
    yield* live.registration
      .setInvite({
        id: inviteId,
        psk: encodeKey32(psk),
        expiresAt: expiresAtMs,
      })
      .pipe(
        Effect.mapError(
          (error) =>
            new PenPhoneError({
              code: "unavailable",
              message: `Pen refused pairing invite: ${error.reason}`,
            }),
        ),
      );
    const settled = yield* Deferred.make<PairSettledOutcome>();
    const previous = yield* Ref.getAndSet(deps.inviteRef, {
      id: inviteId,
      expiresAtMs,
      settled,
    });
    yield* settlePairInvite(previous, { status: 409, reason: "Pairing invite was replaced." });
    return {
      inviteId,
      expiresAt: DateTime.formatIso(DateTime.makeUnsafe(expiresAtMs)),
      expiresAtSeconds,
      nodeId: live.nodeId,
      serverNoisePub: live.serverNoisePub,
      relays: qrRelays,
      pairUrl,
    };
  });

  const submitPair = Effect.fn("PenPhoneRuntime.submitPair")(function* (
    connection: PenPairingConnection,
    input: { readonly label: string; readonly replacesDeviceId?: string },
  ): Effect.fn.Return<SubmitPairResponse> {
    if (!connection.alive()) {
      return { status: 409 as const, reason: "Pairing connection closed." };
    }
    const live = yield* deps.getLive;
    if (
      live === undefined ||
      live.generation !== connection.generation ||
      connection.pairing.meshId !== live.meshId ||
      connection.pairing.self !== live.nodeId
    ) {
      return { status: 409 as const, reason: "Pairing connection is not current." };
    }
    const invite = yield* Ref.get(deps.inviteRef);
    const nowMs = yield* Clock.currentTimeMillis;
    if (invite === undefined || invite.id !== connection.pairing.invite) {
      return { status: 409 as const, reason: "Pairing invite is no longer valid." };
    }
    if (nowMs > invite.expiresAtMs) {
      yield* settlePairInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    if (invite.outcome !== undefined) {
      return {
        status: 409 as const,
        reason:
          invite.outcome.status === 409
            ? invite.outcome.reason
            : "Pairing invite has already completed.",
      };
    }
    if (invite.submission !== undefined) {
      if (
        invite.submission.noisePub === connection.pairing.noisePub &&
        invite.submission.sas === connection.pairing.sas
      ) {
        return { status: 202 as const };
      }
      return { status: 409 as const, reason: "Pairing invite is already in use." };
    }
    const sasBytes = decodeKey32(connection.pairing.sas);
    if (sasBytes === null) {
      return { status: 409 as const, reason: "Invalid pairing SAS." };
    }
    invite.submission = {
      noisePub: connection.pairing.noisePub,
      sas: connection.pairing.sas,
      code: pairingCode(sasBytes),
      label: cleanLabel(input.label),
      ...(input.replacesDeviceId === undefined ? {} : { replacesDeviceId: input.replacesDeviceId }),
    };
    return { status: 202 as const };
  });

  const awaitPairResult = Effect.fn("PenPhoneRuntime.awaitPairResult")(function* (
    connection: PenPairingConnection,
  ): Effect.fn.Return<PairResultResponse> {
    if (!connection.alive()) {
      return { status: 409 as const, reason: "Pairing connection closed." };
    }
    const live = yield* deps.getLive;
    if (
      live === undefined ||
      live.generation !== connection.generation ||
      connection.pairing.meshId !== live.meshId ||
      connection.pairing.self !== live.nodeId
    ) {
      return { status: 409 as const, reason: "Pairing connection is not current." };
    }
    const invite = yield* Ref.get(deps.inviteRef);
    if (
      invite === undefined ||
      invite.id !== connection.pairing.invite ||
      invite.submission === undefined ||
      invite.submission.noisePub !== connection.pairing.noisePub ||
      invite.submission.sas !== connection.pairing.sas
    ) {
      return { status: 409 as const, reason: "No matching pairing request." };
    }
    if (invite.outcome !== undefined) return invite.outcome;
    const nowMs = yield* Clock.currentTimeMillis;
    const remainingMs = invite.expiresAtMs - nowMs;
    if (remainingMs <= 0) {
      yield* settlePairInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    const waitMs = Math.min(Duration.toMillis(PAIR_RESULT_HOLD), remainingMs);
    const outcome = yield* Effect.raceFirst(
      Effect.sleep(Duration.millis(waitMs)).pipe(Effect.as(Option.none<PairSettledOutcome>())),
      (deps.onPairResultArmed ?? Effect.void).pipe(
        Effect.andThen(Deferred.await(invite.settled)),
        Effect.map(Option.some),
      ),
    );
    if (Option.isSome(outcome)) return outcome.value;
    const afterMs = yield* Clock.currentTimeMillis;
    if (afterMs >= invite.expiresAtMs) {
      yield* settlePairInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return { status: 409 as const, reason: "Pairing invite expired." };
    }
    return { status: 204 as const };
  });

  const approvePair = Effect.fn("PenPhoneRuntime.approvePair")(function* (input: {
    readonly inviteId: string;
    readonly sas: string;
    readonly scopes?: ReadonlyArray<AuthEnvironmentScope>;
    readonly canReplace?: boolean;
  }) {
    const invite = yield* Ref.get(deps.inviteRef);
    if (invite === undefined || invite.id !== input.inviteId) {
      return yield* new PenPhoneError({
        code: "not_found",
        message: "Pairing invite not found.",
      });
    }
    const nowMs = yield* Clock.currentTimeMillis;
    if (nowMs > invite.expiresAtMs) {
      yield* settlePairInvite(invite, { status: 409, reason: "Pairing invite expired." });
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Pairing invite expired.",
      });
    }
    if (invite.outcome !== undefined) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Pairing invite has already been resolved.",
      });
    }
    const submission = invite.submission;
    if (submission === undefined) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "No phone has connected to this pairing invite yet.",
      });
    }
    const trimmedSas = input.sas.trim();
    const compactCode = trimmedSas.replace(/\s+/gu, "");
    if (!safeEqual(compactCode, submission.code) && !safeEqual(trimmedSas, submission.sas)) {
      return yield* new PenPhoneError({
        code: "conflict",
        message: "Verification code does not match.",
      });
    }
    const enrolled = yield* deps.enrollClient({
      noisePub: submission.noisePub,
      label: submission.label,
      scopes: input.scopes ?? [AuthOrchestrationReadScope],
      principalKind: "person",
      ...(input.canReplace === undefined ? {} : { canReplace: input.canReplace }),
      ...(submission.replacesDeviceId === undefined
        ? {}
        : { replacesDeviceId: submission.replacesDeviceId }),
    });
    const live = yield* deps.getLive;
    if (live?.registration.cancelInvite !== undefined) {
      yield* live.registration.cancelInvite({ id: invite.id }).pipe(Effect.ignore);
    }
    const environment = yield* deps.resolveEnvironmentInfo;
    const outcome: PairSettledOutcome = {
      status: 200,
      deviceId: enrolled.deviceId,
      environmentId: environment.environmentId,
      label: environment.label,
    };
    yield* settlePairInvite(invite, outcome);
    return {
      deviceId: enrolled.deviceId,
      environmentId: environment.environmentId,
      label: environment.label,
    };
  });

  const declinePair = Effect.fn("PenPhoneRuntime.declinePair")(function* (input: {
    readonly inviteId: string;
  }) {
    const invite = yield* Ref.get(deps.inviteRef);
    if (invite === undefined || invite.id !== input.inviteId) {
      return yield* new PenPhoneError({
        code: "not_found",
        message: "Pairing invite not found.",
      });
    }
    yield* settlePairInvite(invite, { status: 409, reason: "Pairing was declined." });
    const live = yield* deps.getLive;
    if (live?.registration.cancelInvite !== undefined) {
      yield* live.registration.cancelInvite({ id: invite.id }).pipe(Effect.ignore);
    }
    yield* Ref.update(deps.inviteRef, (current) =>
      current?.id === input.inviteId ? undefined : current,
    );
    return { declined: true as const };
  });

  return {
    mintPairInvite,
    submitPair,
    awaitPairResult,
    approvePair,
    declinePair,
  };
};
