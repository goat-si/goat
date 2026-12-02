import type { EnvironmentId } from "@goat/contracts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";

import { type EnvironmentCatalogState, enabledEnvironmentIds } from "./connections.ts";
import type { EnvironmentShellState, EnvironmentShellStatus } from "./shell.ts";

export interface EnvironmentShellSummary {
  readonly hasSnapshot: boolean;
  readonly hasSynchronizingShell: boolean;
  readonly hasCachedShell: boolean;
  readonly hasLiveShell: boolean;
  readonly firstError: string | null;
}

const EMPTY_ENVIRONMENT_SHELL_SUMMARY: EnvironmentShellSummary = Object.freeze({
  hasSnapshot: false,
  hasSynchronizingShell: false,
  hasCachedShell: false,
  hasLiveShell: false,
  firstError: null,
});

function shellSummariesEqual(
  left: EnvironmentShellSummary,
  right: EnvironmentShellSummary,
): boolean {
  return (
    left.hasSnapshot === right.hasSnapshot &&
    left.hasSynchronizingShell === right.hasSynchronizingShell &&
    left.hasCachedShell === right.hasCachedShell &&
    left.hasLiveShell === right.hasLiveShell &&
    left.firstError === right.firstError
  );
}

export function createEnvironmentShellSummaryAtom(input: {
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  readonly shellStateValueAtom: (environmentId: EnvironmentId) => Atom.Atom<EnvironmentShellState>;
}) {
  // Isolate status/snapshot/error per environment so streaming deltas never re-scan all peers.
  const environmentSummaryAtom = Atom.family((environmentId: EnvironmentId) => {
    let previous: {
      readonly status: EnvironmentShellStatus;
      readonly hasSnapshot: boolean;
      readonly error: string | null;
    } = {
      status: "empty",
      hasSnapshot: false,
      error: null,
    };
    return Atom.make((get) => {
      const state = get(input.shellStateValueAtom(environmentId));
      const status = state.status;
      const hasSnapshot = Option.isSome(state.snapshot);
      const error = Option.getOrNull(state.error);
      if (
        previous.status === status &&
        previous.hasSnapshot === hasSnapshot &&
        previous.error === error
      ) {
        return previous;
      }
      previous = { status, hasSnapshot, error };
      return previous;
    }).pipe(Atom.withLabel(`environment-shell-summary-entry:${environmentId}`));
  });
  let previousSummary = EMPTY_ENVIRONMENT_SHELL_SUMMARY;
  return Atom.make((get) => {
    let hasSnapshot = false;
    let hasSynchronizingShell = false;
    let hasCachedShell = false;
    let hasLiveShell = false;
    let firstError: string | null = null;

    for (const environmentId of enabledEnvironmentIds(get(input.catalogValueAtom))) {
      const entry = get(environmentSummaryAtom(environmentId));
      hasSynchronizingShell ||= entry.status === "synchronizing";
      hasCachedShell ||= entry.status === "cached";
      hasLiveShell ||= entry.status === "live";
      if (firstError === null) {
        firstError = entry.error;
      }
      if (!entry.hasSnapshot) {
        continue;
      }
      hasSnapshot = true;
    }

    const next: EnvironmentShellSummary = {
      hasSnapshot,
      hasSynchronizingShell,
      hasCachedShell,
      hasLiveShell,
      firstError,
    };
    if (shellSummariesEqual(previousSummary, next)) {
      return previousSummary;
    }
    previousSummary = next;
    return previousSummary;
  }).pipe(Atom.withLabel("environment-shell-summary"));
}
