import { admissionSqlError, ReaderAdmissionOverloadError } from "@goat/shared/readerAdmission";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Semaphore from "effect/Semaphore";

export const makeFilteredScanAdmission = () => {
  const admissions = Semaphore.makeUnsafe(10);
  const scans = Semaphore.makeUnsafe(2);
  const overload = () => admissionSqlError(new ReaderAdmissionOverloadError());
  return <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    Effect.scoped(
      Effect.gen(function* () {
        yield* scans
          .takeScoped(1)
          .pipe(
            Effect.timeoutOrElse({ duration: "10 seconds", orElse: () => Effect.fail(overload()) }),
          );
        return yield* effect;
      }),
    ).pipe(
      admissions.withPermitsIfAvailable(1),
      Effect.flatMap(
        Option.match({ onNone: () => Effect.fail(overload()), onSome: Effect.succeed }),
      ),
    );
};
