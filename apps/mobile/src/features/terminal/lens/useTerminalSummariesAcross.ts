import type { TerminalSummary } from "@goat/contracts";
import { AuthTerminalReadScope, type EnvironmentId } from "@goat/contracts";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import { useSyncExternalStore } from "react";

import { appAtomRegistry } from "../../../state/atom-registry";
import { readEnvironmentScope } from "../../../state/session";
import { terminalEnvironment } from "../../../state/terminal";

export interface MachineTerminalSummary {
  readonly environmentId: EnvironmentId;
  readonly summary: TerminalSummary;
}

const EMPTY: ReadonlyArray<MachineTerminalSummary> = [];
const cache = new Map<string, { readonly values: ReadonlyArray<unknown>; readonly result: ReadonlyArray<MachineTerminalSummary> }>();

function metadataAtom(environmentId: EnvironmentId) {
  return terminalEnvironment.metadata({ environmentId, input: null });
}

function readAll(key: string, environmentIds: ReadonlyArray<EnvironmentId>): ReadonlyArray<MachineTerminalSummary> {
  if (environmentIds.length === 0) return EMPTY;
  const values = environmentIds.map((id) => appAtomRegistry.get(metadataAtom(id)));
  const previous = cache.get(key);
  if (previous && previous.values.length === values.length && previous.values.every((value, index) => value === values[index])) {
    return previous.result;
  }
  const result = environmentIds.flatMap((environmentId, index) =>
    readSummaries(values[index]).map((summary) => ({ environmentId, summary })),
  );
  cache.set(key, { values, result });
  return result;
}

function readSummaries(
  value: AsyncResult.AsyncResult<ReadonlyArray<TerminalSummary>, unknown> | undefined,
): ReadonlyArray<TerminalSummary> {
  if (value === undefined) return [];
  return Option.getOrElse(AsyncResult.value(value), (): ReadonlyArray<TerminalSummary> => []);
}

/**
 * Every terminal on the given machines that this connection may watch, for the Threads tab's Terminals chip and list.
 * Subscribing keeps each machine's terminal list live while the Threads tab shows it.
 */
export function useTerminalSummariesAcross(
  environmentIds: ReadonlyArray<EnvironmentId>,
): ReadonlyArray<MachineTerminalSummary> {
  const readable = environmentIds.filter((id) => readEnvironmentScope(id, AuthTerminalReadScope));
  const key = readable.join("|");
  return useSyncExternalStore(
    (listener) => {
      const stops = readable.map((id) => appAtomRegistry.subscribe(metadataAtom(id), listener));
      return () => {
        for (const stop of stops) stop();
      };
    },
    () => readAll(key, readable),
    () => EMPTY,
  );
}
