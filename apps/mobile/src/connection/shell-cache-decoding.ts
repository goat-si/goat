import { StoredOrchestrationShellSnapshot } from "@goat2/client-runtime/platform";
import { deferPullRequests, detachPullRequests } from "@goat2/client-runtime/state/shell";
import * as Effect from "effect/Effect";
import * as Predicate from "effect/Predicate";
import * as Schema from "effect/Schema";

const decodeJson = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Unknown));
const decodeStoredShell = Schema.decodeUnknownEffect(StoredOrchestrationShellSnapshot);

/** Defer pull request decoding until after the thread list can paint. */
export const decodeStoredShellSnapshot = Effect.fnUntraced(function* (raw: string) {
  const parsed = yield* decodeJson(raw);
  return yield* decodeStoredShellSnapshotValue(parsed);
});

/** `decodeStoredShellSnapshot` for a record already parsed (or assembled from per-row cache rows). */
export const decodeStoredShellSnapshotValue = Effect.fnUntraced(function* (parsed: unknown) {
  const rawLinks = Predicate.isObject(parsed) ? detachPullRequests(parsed.snapshot) : [];
  const stored = yield* decodeStoredShell(parsed);
  return { ...stored, snapshot: deferPullRequests(stored.snapshot, rawLinks) };
});
