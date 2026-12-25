// The offline cache's entry points for code every page loads: the cache itself (offlineCopies.ts) is a chunk of its own, and
// without it nothing is saved and nothing else changes.
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { ArtifactRef } from "../api.ts";

/** After startup, or after the opened version had time to load. */
const FOLLOW_AFTER_MS = 10_000;
const KEEP_AFTER_MS = 1_500;

function withCopies(run: (copies: typeof import("./offlineCopies.ts")) => unknown): void {
  void import("./offlineCopies.ts").then(run).catch(() => undefined);
}

/** Drops saved copies as their artifacts change, on every machine with copies, while the app is open. */
export function followSavedArtifacts(client: HostClient): () => void {
  const timer = setTimeout(() => withCopies((copies) => copies.followCopies(client)), FOLLOW_AFTER_MS);
  return () => clearTimeout(timer);
}

/** Saves the latest version of an artifact a person opened. */
export function keepOpenedArtifact(client: HostClient, artifact: ArtifactRef, record: ArtifactRecord): void {
  setTimeout(() => withCopies((copies) => copies.keepCopy(client, artifact, record)), KEEP_AFTER_MS);
}

export function forgetDeletedArtifact(machine: MachineRef | null, artifactId: string): void {
  withCopies((copies) => copies.forgetCopy(machine, artifactId));
}
