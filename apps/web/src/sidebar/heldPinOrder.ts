import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));

/** The pinned rows in a dropped order; rows the drop did not list (pinned since) keep their place after it. */
export function heldPinOrder<T extends Pick<EnvironmentThreadShell, "environmentId" | "id">>(rows: ReadonlyArray<T>, order: ReadonlyArray<string>): T[] {
  const at = new Map(order.map((key, index) => [key, index]));
  const listed = rows
    .flatMap((row) => {
      const index = at.get(keyOf(row));
      return index === undefined ? [] : [{ row, index }];
    })
    .sort((a, b) => a.index - b.index)
    .map(({ row }) => row);
  return [...listed, ...rows.filter((row) => !at.has(keyOf(row)))];
}
