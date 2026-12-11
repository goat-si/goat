import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";
import {
  ARTIFACT_LIST_PAGE,
  ArtifactsLocalError,
  readAllArtifactPages,
  type ArtifactDetail,
  type ArtifactDeleted,
  type ArtifactText,
  type ArtifactWrite,
} from "./artifactsModel";

export {
  ArtifactsLocalError,
  type ArtifactDetail,
  type ArtifactKind,
  type ArtifactRecord,
  type ArtifactText,
  type ArtifactVersionRecord,
  type ArtifactsLocalErrorCode,
} from "./artifactsModel";

// Durable artifacts on the paired machine (host `artifact_list`, `artifact_get`, `artifact_read_text`,
// `artifact_set_pinned`), reached through the goat2.artifact* methods of @goat2/client-runtime (goat2/session.ts).
// Mutations are authorized by the paired host's phone policy.

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/** Host error text, else null (the screen shows its own words). */
export function artifactsErrorMessage(error: unknown): string | null {
  if (error instanceof ArtifactsLocalError) return null;
  if (typeof error === "object" && error !== null) {
    const message = (error as { readonly message?: unknown }).message;
    if (typeof message === "string" && message.trim().length > 0) return message.trim();
  }
  return null;
}

/** The host refused a pin because the version cap (25) is reached. */
export function isPinLimitError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const rec = error as { readonly code?: unknown; readonly reason?: unknown; readonly message?: unknown };
  return [rec.code, rec.reason, rec.message].some(
    (value) => typeof value === "string" && value.includes("pinned_version_limit_exceeded"),
  );
}

function call(method: string, payload: unknown) {
  return Effect.gen(function* () {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new ArtifactsLocalError("not_connected"));
    }
    const fn = (session.value.client as unknown as DynamicClient)[method];
    if (typeof fn !== "function") {
      return yield* Effect.fail(new ArtifactsLocalError("unavailable"));
    }
    return yield* fn(payload);
  });
}

export const listArtifactsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "list artifacts",
  execute: Effect.fn("MobileArtifacts.list")(function* (_input: Record<string, never> = {}) {
    // Every page, so search and grouping see every artifact on the machine.
    return yield* readAllArtifactPages((cursor) =>
      call("goat2.artifactList", { limit: ARTIFACT_LIST_PAGE, ...(cursor !== null ? { cursor } : {}) }),
    );
  }),
});

export const getArtifactCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read artifact versions",
  execute: Effect.fn("MobileArtifacts.get")(function* (input: { readonly artifactId: string }) {
    const value = (yield* call("goat2.artifactGet", { artifactId: input.artifactId })) as ArtifactDetail | null;
    if (value === null || !Array.isArray(value.versions)) {
      return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    }
    return value;
  }),
});

export const readArtifactTextCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read artifact",
  execute: Effect.fn("MobileArtifacts.readText")(function* (input: {
    readonly artifactId: string;
    readonly version: number;
  }) {
    const value = (yield* call("goat2.artifactReadText", {
      artifactId: input.artifactId,
      version: input.version,
    })) as ArtifactText | null;
    if (value === null || typeof value.text !== "string") {
      return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    }
    return value;
  }),
});

export const setArtifactPinnedCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "pin artifact version",
  execute: Effect.fn("MobileArtifacts.setPinned")(function* (input: {
    readonly artifactId: string;
    readonly version: number;
    readonly pinned: boolean;
  }) {
    const value = (yield* call("goat2.artifactSetPinned", input)) as ArtifactDetail | null;
    if (value === null || !Array.isArray(value.versions)) {
      return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    }
    return value;
  }),
});

export const deleteArtifactCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "delete artifact",
  execute: Effect.fn("MobileArtifacts.delete")(function* (input: { readonly artifactId: string; readonly expectedVersion: number }) {
    const value = (yield* call("goat2.artifactDelete", input)) as ArtifactDeleted | null;
    if (value == null || value.artifact == null || typeof value.replayed !== "boolean") return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    return value;
  }),
});

export const renameArtifactCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "rename artifact",
  execute: Effect.fn("MobileArtifacts.rename")(function* (input: { readonly artifactId: string; readonly title: string }) {
    const value = (yield* call("goat2.artifactRename", input)) as ArtifactDetail | null;
    if (value == null || value.artifact == null || !Array.isArray(value.versions)) return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    return value;
  }),
});

export const restoreArtifactCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "restore artifact version",
  execute: Effect.fn("MobileArtifacts.restore")(function* (input: { readonly artifactId: string; readonly version: number; readonly expectedVersion: number }) {
    const value = (yield* call("goat2.artifactRestore", input)) as ArtifactWrite | null;
    if (value == null || value.artifact == null || value.version == null || typeof value.replayed !== "boolean") return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    return value;
  }),
});

export const updateArtifactCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "update artifact",
  execute: Effect.fn("MobileArtifacts.update")(function* (input: { readonly artifactId: string; readonly expectedVersion: number; readonly text: string }) {
    const value = (yield* call("goat2.artifactUpdate", input)) as ArtifactWrite | null;
    if (value == null || value.artifact == null || value.version == null || typeof value.replayed !== "boolean") return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    return value;
  }),
});

export const setArtifactStarredCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "star artifact",
  execute: Effect.fn("MobileArtifacts.setStarred")(function* (input: { readonly artifactId: string; readonly starred: boolean }) {
    const value = (yield* call("goat2.artifactSetStarred", input)) as ArtifactDetail | null;
    if (value == null || value.artifact == null || !Array.isArray(value.versions)) return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
    return value;
  }),
});

