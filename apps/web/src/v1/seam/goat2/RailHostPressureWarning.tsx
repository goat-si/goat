// The rail's machine warning (upstream t3code 70709c4d4d #44713 SidebarHostPressureWarning.tsx, MIT, adapted: GOAT 2
// shows it in the rail footer beside ProviderUpdatesAction, reads the fleet feed (hostLoad.ts), and lists no agents:
// the host does not send per-agent memory or CPU, so the upstream "heaviest agents" list and its Force stop are not
// here). One notice however many machines are strained, so the rail never fills with warnings.
import { useGT } from "gt-react";
import { memo } from "react";

import { TriangleAlertIcon } from "../../components/solar";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../../components/ui/popover";
import { formatBytes } from "../../lib/formatBytes";
import { type StrainKind, type StrainedMachine, strainedMachines, useFleetLoad } from "./hostLoad";

type GT = ReturnType<typeof useGT>;

export const RailHostPressureWarning = memo(function RailHostPressureWarning() {
  const gt = useGT();
  const { snapshot, connected } = useFleetLoad();
  const strained = strainedMachines(snapshot, connected);
  const first = strained[0];
  if (first === undefined) return null;
  const several = (snapshot?.machines.length ?? 0) > 1;
  const only = strained.length === 1 ? first : null;
  const title =
    only === null ? machinesTitle(gt, strained) : kindTitle(gt, only.kinds[0] ?? "cpu", several ? only.name : null);
  return (
    <Popover>
      <PopoverTrigger
        render={
          <button
            type="button"
            aria-label={title}
            title={title}
            data-host-pressure={strained.map((entry) => entry.nodeId).join(" ")}
            className="inline-flex size-10 shrink-0 cursor-pointer items-center justify-center rounded-lg bg-sidebar-control-surface text-warning outline-hidden ring-ring transition-colors hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset"
          />
        }
      >
        <TriangleAlertIcon className="size-4" aria-hidden />
      </PopoverTrigger>
      <PopoverPopup side="right" align="end">
        {only === null ? (
          <MachinesDetails strained={strained} />
        ) : (
          <KindExplanations kinds={only.kinds} machine={only} machineName={several ? only.name : null} />
        )}
      </PopoverPopup>
    </Popover>
  );
});

function machinesTitle(gt: GT, strained: ReadonlyArray<StrainedMachine>): string {
  const count = strained.length;
  const groups = new Set(strained.map((entry) => entry.kinds[0] ?? "cpu"));
  if (groups.size > 1) return gt("{count} machines need attention", { count });
  switch ([...groups][0]) {
    case "memory":
      return gt("Memory is slowing agents on {count} machines", { count });
    case "disk":
      return gt("{count} machines are almost out of disk space", { count });
    case "folders":
      return gt("Workspace folders are not responding on {count} machines", { count });
    default:
      return gt("{count} machines are overloaded", { count });
  }
}

function kindTitle(gt: GT, kind: StrainKind, name: string | null): string {
  switch (kind) {
    case "memory":
      return name === null ? gt("Memory is slowing agents down") : gt("Memory is slowing agents on {name}", { name });
    case "disk":
      return name === null ? gt("Almost out of disk space") : gt("{name} is almost out of disk space", { name });
    case "cpu":
      return name === null ? gt("Machine overloaded") : gt("{name} is overloaded", { name });
    case "folders":
      return name === null
        ? gt("A workspace folder is not responding")
        : gt("A workspace folder on {name} is not responding", { name });
  }
}

/** Without a single machine's reading, the disk explanation leaves out the free space. */
function kindExplanation(gt: GT, kind: StrainKind, machine: StrainedMachine | null): string {
  switch (kind) {
    case "memory":
      return gt(
        "Agents keep waiting while the system frees up memory, so they may stop responding. Stopping an agent helps the rest.",
      );
    case "disk":
      return machine === null
        ? gt("Agents fail once the disk is full. Remove worktrees you no longer need.")
        : gt(
            "{free} left where GOAT keeps its data and worktrees. Agents fail once it is full. Remove worktrees you no longer need.",
            { free: formatBytes(machine.diskFreeBytes) },
          );
    case "cpu":
      return gt("Work waits for a free CPU most of the time, so agents and builds run slowly.");
    case "folders":
      return gt(
        "Files, Git and agents in these folders fail until their disk answers. On a Mac this is usually a privacy prompt waiting for approval.",
      );
  }
}

function KindExplanations(props: {
  readonly kinds: ReadonlyArray<StrainKind>;
  readonly machine: StrainedMachine | null;
  readonly machineName: string | null;
}) {
  const gt = useGT();
  return props.kinds.map((kind, index) => (
    <div key={kind} className={index === 0 ? undefined : "mt-3"}>
      <PopoverTitle>{kindTitle(gt, kind, props.machineName)}</PopoverTitle>
      <p className="mt-1 max-w-64 text-xs text-muted-foreground">{kindExplanation(gt, kind, props.machine)}</p>
      {kind === "folders" && props.machine !== null ? <FolderList folders={props.machine.folders} /> : null}
    </div>
  ));
}

/** Each folder that does not answer with the host's own hint (on a Mac: the prompt to answer or the Full Disk Access
 * grant, naming the host binary). */
function FolderList(props: { readonly folders: StrainedMachine["folders"] }) {
  return (
    <ul className="mt-2 max-w-72 space-y-2" data-folders-not-responding="">
      {props.folders.map((folder) => (
        <li key={folder.path} className="text-xs">
          <p className="break-all font-mono">{folder.path}</p>
          <p className="mt-0.5 text-muted-foreground">{folder.hint}</p>
        </li>
      ))}
    </ul>
  );
}

/** Each problem is explained once; each machine then lists its own problems. */
function MachinesDetails(props: { readonly strained: ReadonlyArray<StrainedMachine> }) {
  const gt = useGT();
  const kinds = (["memory", "disk", "cpu", "folders"] as const).filter((kind) =>
    props.strained.some((entry) => entry.kinds.includes(kind)),
  );
  return (
    <>
      <KindExplanations kinds={kinds} machine={null} machineName={null} />
      {props.strained.map((entry) => (
        <section key={entry.nodeId} className="mt-3 border-t border-border/60 pt-2">
          <p className="truncate text-xs font-medium">{entry.name}</p>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {entry.kinds.map((kind) => kindTitle(gt, kind, null)).join(" · ")}
          </p>
          {entry.folders.length > 0 ? <FolderList folders={entry.folders} /> : null}
        </section>
      ))}
    </>
  );
}
