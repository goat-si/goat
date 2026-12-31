import type { MachineRef } from "@goat2/contracts-rs";
import { useState } from "react";
import { keptPlace, useKeptText } from "../ui-state/keptText.ts";
import type { RoutineEntry } from "../settings/routines/types.ts";

/** Reconnecting can replace the inspector. Keep only an id across mounts, never a host row with webhook credentials. */
export function useBotRoutineEdit(machine: MachineRef | null, thread: string | null, routines: readonly RoutineEntry[]) {
  const nodeId = machine?.nodeId ?? null;
  const scope = keptPlace("open-routine-form", "bot", nodeId, thread);
  const [id, remember] = useKeptText<string>(scope);
  const [selected, setSelected] = useState<{ scope: string; row: RoutineEntry } | null>(null);
  const editing = selected?.scope === scope && selected.row.id === id
    ? selected.row : routines.find((item) => item.id === id) ?? null;
  if (editing && selected?.row !== editing) setSelected({ scope, row: editing });
  if (!editing && selected) setSelected(null);
  return {
    editing,
    editPlace: keptPlace("edit-routine", nodeId, thread, id),
    setEditing: (item: RoutineEntry | null) => remember(item?.id),
  };
}
