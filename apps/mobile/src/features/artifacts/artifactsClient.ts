import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";

// Durable artifacts on the paired machine (host `artifact_list`, `artifact_get`, `artifact_read_text`,
// `artifact_set_pinned`), reached through the goat2.artifact* methods of @goat/client-runtime (goat2/session.ts).
// The host lets a phone read artifacts and pin versions; creating or changing text stays on the desktop.

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

export type ArtifactKind = "html" | "markdown" | "svg" | "mermaid" | "chart_json" | "code" | (string & {});

export interface ArtifactRecord {
  readonly artifactId: string;
  readonly title: string;
  readonly kind: ArtifactKind;
  readonly latestVersion: number;
  readonly latestVersionId: string;
  readonly updatedAtMs: number;
  readonly createdAtMs: number;
}

export interface ArtifactVersionRecord {
  readonly artifactId: string;
  readonly version: number;
  readonly versionId: string;
  readonly contentSha256: string;
  readonly rawBytes: number;
  readonly pinned: boolean;
  readonly change: string;
  readonly createdAtMs: number;
}

export interface ArtifactDetail {
  readonly artifact: ArtifactRecord;
  /** Newest first. */
  readonly versions: ReadonlyArray<ArtifactVersionRecord>;
}

export interface ArtifactText {
  readonly artifact: ArtifactRecord;
  readonly version: ArtifactVersionRecord;
  readonly text: string;
}

export type ArtifactsLocalErrorCode = "not_connected" | "unavailable" | "bad_answer";

export class ArtifactsLocalError extends Error {
  readonly code: ArtifactsLocalErrorCode;

  constructor(code: ArtifactsLocalErrorCode) {
    super(code);
    this.name = "ArtifactsLocalError";
    this.code = code;
  }
}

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

function asRecordList(value: unknown): ReadonlyArray<ArtifactRecord> {
  const list = (value as { readonly artifacts?: unknown } | null)?.artifacts;
  return Array.isArray(list) ? (list as ReadonlyArray<ArtifactRecord>) : [];
}

export const listArtifactsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "list artifacts",
  execute: Effect.fn("MobileArtifacts.list")(function* (_input: Record<string, never> = {}) {
    const value = yield* call("goat2.artifactList", { limit: 200 });
    return asRecordList(value);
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

