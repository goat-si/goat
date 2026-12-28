// The multi-computer parts of the Routines page (#7636): a heading per computer, what a computer that did not answer says,
// and the way from an empty computer to the ones that have routines.
import "../../i18n/groups/settingsRoutines.ts";
import { useState, type ReactNode } from "react";
import type { HostClient } from "../../host/client.ts";
import { ScopedClientProvider } from "../../host/HostProvider.tsx";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { CARD_STYLE, SECONDARY_BUTTON } from "../projects/styles.tsx";
import { SettingsMachinesSvg } from "../settingsNavIcons.tsx";
import { computerRoutinesClient, unreachableText } from "./computerRoutines.ts";
import type { RoutineComputer, RoutineComputerStatus, RoutineEntry } from "./types.ts";
import type { RoutinesElsewhere, RoutinesScope } from "./useRoutinesComputers.tsx";

/** The empty list's title with its computer's name; null when the page only knows this computer. A computer that did not
 * answer may have routines, so "any computer" is said only when every one answered. */
export function routinesEmptyTitle(
  scope: RoutinesScope | null,
  computers: readonly RoutineComputerStatus[],
  webT: ReturnType<typeof useWebT>,
): string | null {
  if (scope === null) return null;
  if (scope.computer) return webT("settings.routines.computers.empty", { machine: scope.computer.name });
  return webT(computers.some((item) => item.problem !== null) ? "settings.routines.computers.emptyAnswered" : "settings.routines.computers.emptyAll");
}

/** A count over the computers that answered: "5+" while one of them did not, because it may have more. */
export function routineCountText(count: number, computers: readonly RoutineComputerStatus[] | undefined): string {
  return computers?.some((item) => item.problem !== null) ? count + "+" : String(count);
}

/** Routines by computer, in the order the computers first appear (this one first). */
export function routineComputerGroups(
  routines: readonly RoutineEntry[],
): readonly { readonly computer: RoutineComputer; readonly routines: readonly RoutineEntry[] }[] {
  const groups = new Map<string, { computer: RoutineComputer; routines: RoutineEntry[] }>();
  for (const routine of routines) {
    if (!routine.computer) continue;
    const group = groups.get(routine.computer.nodeId);
    if (group) group.routines.push(routine);
    else groups.set(routine.computer.nodeId, { computer: routine.computer, routines: [routine] });
  }
  return [...groups.values()].sort((a, b) => Number(b.computer.isLocal) - Number(a.computer.isLocal));
}

export function ComputerHeading({ computer, count }: { readonly computer: RoutineComputer; readonly count: number }) {
  const webT = useWebT();
  return (
    <h2 style={{ alignItems: "center", display: "flex", gap: 8, margin: 0, ...text(13, INK, 600) }}>
      <span style={{ color: MUTED, display: "inline-flex", flexShrink: 0 }}><SettingsMachinesSvg size={14} /></span>
      <span style={{ minWidth: 0, overflowWrap: "anywhere" }}>{computer.name}</span>
      {computer.isLocal ? <span style={text(12, MUTED)}>{webT("settings.routines.computers.this")}</span> : null}
      <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>{count}</span>
    </h2>
  );
}

/** One quiet line per computer whose routines are missing from the list. */
export function ComputerProblems({ computers }: { readonly computers: readonly RoutineComputerStatus[] }) {
  const problems = computers.filter((item) => item.problem !== null);
  if (problems.length === 0) return null;
  return (
    <ul role="status" style={{ display: "flex", flexDirection: "column", gap: 4, listStyle: "none", margin: 0, padding: 0 }}>
      {problems.map(({ computer, problem }) => (
        <li key={computer.nodeId} data-routines-unreached={computer.nodeId} style={{ alignItems: "center", display: "flex", gap: 8, ...text(12, MUTED) }}>
          <span style={{ display: "inline-flex", flexShrink: 0 }}><SettingsMachinesSvg size={14} /></span>
          <span>{problem}</span>
        </li>
      ))}
    </ul>
  );
}

/** The chosen computer is not connected: its routines are unknown, which is not the same as none. */
export function UnreachableComputer({ computer, onShowAll }: { readonly computer: RoutineComputer; readonly onShowAll: () => void }) {
  const webT = useWebT();
  return (
    <section role="status" data-routines-offline={computer.nodeId} style={{ ...CARD_STYLE, alignItems: "flex-start" }}>
      <div style={text(14, INK, 600)}>{unreachableText(computer)}</div>
      <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.routines.computers.offlineBody")}</p>
      <button type="button" data-routine-btn="secondary" data-routines-show-all-computers="" onClick={onShowAll} style={SECONDARY_BUTTON}>
        {webT("settings.routines.computers.showAll")}
      </button>
    </section>
  );
}

/** "Computer A has 4 routines", each a click away. */
export function ElsewhereList({ elsewhere, onSelect }: { readonly elsewhere: readonly RoutinesElsewhere[]; readonly onSelect: (nodeId: string) => void }) {
  const webT = useWebT();
  if (elsewhere.length === 0) return null;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      {elsewhere.map(({ computer, count }) => (
        <button key={computer.nodeId} type="button" className="rt-elsewhere-row" data-routines-elsewhere={computer.nodeId} onClick={() => onSelect(computer.nodeId)}>
          <span style={{ minWidth: 0, overflowWrap: "anywhere", ...text(13, INK) }}>
            {count === 1
              ? webT("settings.routines.computers.elsewhereOne", { machine: computer.name })
              : webT("settings.routines.computers.elsewhereMany", { machine: computer.name, count })}
          </span>
          <span style={{ flexShrink: 0, ...text(12, INK, 500) }}>{webT("settings.routines.computers.show")}</span>
        </button>
      ))}
    </div>
  );
}

/** Everything inside a routine's card asks the computer the routine is on. */
export function RemoteRoutineClient({ client, computer, children }: { readonly client: HostClient; readonly computer: RoutineComputer; readonly children: ReactNode }) {
  const [bound, setBound] = useState(() => ({ client, computer, scoped: computerRoutinesClient(client, computer) }));
  let active = bound;
  if (bound.client !== client || bound.computer.nodeId !== computer.nodeId || bound.computer.name !== computer.name) {
    active = { client, computer, scoped: computerRoutinesClient(client, computer) };
    setBound(active);
  }
  return <ScopedClientProvider client={active.scoped}>{children}</ScopedClientProvider>;
}
