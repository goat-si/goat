import type { AuthSessionId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Stream from "effect/Stream";

import type * as AuthSessions from "../persistence/AuthSessions.ts";

export type SessionRevocationEvent =
  | {
      readonly kind: "session";
      readonly sessionId: AuthSessionId;
      readonly penBindingSignPub?: string;
    }
  | {
      readonly kind: "all-except";
      readonly keepSessionId?: AuthSessionId;
    };

export const make = Effect.fn("SessionRevocations.make")(function* (
  authSessions: AuthSessions.AuthSessionRepository["Service"],
) {
  const pubSub = yield* PubSub.sliding<SessionRevocationEvent>(256);

  const lookupPenBindingSignPub = (sessionId: AuthSessionId) =>
    authSessions.getById({ sessionId }).pipe(
      Effect.map(
        Option.match({
          onNone: () => undefined,
          onSome: (row) => row.penBinding?.signPub,
        }),
      ),
      Effect.orElseSucceed(() => undefined),
    );

  const publishSession = (sessionId: AuthSessionId, penBindingSignPub?: string) =>
    PubSub.publish(pubSub, {
      kind: "session",
      sessionId,
      ...(penBindingSignPub === undefined ? {} : { penBindingSignPub }),
    }).pipe(Effect.asVoid);

  const publishEnded = (ended: ReadonlyArray<AuthSessionId>) =>
    Effect.forEach(
      ended,
      (sessionId) =>
        lookupPenBindingSignPub(sessionId).pipe(
          Effect.flatMap((penBindingSignPub) => publishSession(sessionId, penBindingSignPub)),
        ),
      { discard: true },
    );

  const publishAllExcept = (keepSessionId: AuthSessionId) =>
    PubSub.publish(pubSub, { kind: "all-except", keepSessionId }).pipe(Effect.asVoid);

  return {
    get stream() {
      return Stream.fromPubSub(pubSub);
    },
    lookupPenBindingSignPub,
    publishSession,
    publishEnded,
    publishAllExcept,
  };
});
