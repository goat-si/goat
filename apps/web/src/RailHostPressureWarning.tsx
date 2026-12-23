// The rail's machine warning (upstream t3code 70709c4d4d #44713 SidebarHostPressureWarning.tsx, MIT, adapted: GOAT 2
// shows it in the rail footer beside ProviderUpdatesAction and reads the fleet feed (hostLoad.ts)). Each machine lists
// its heaviest agents with Stop and Move (HostPressureAgents.tsx, its own chunk). One notice however many machines are strained, so the
// rail never fills with warnings.
import { memo } from "react";

import { useWebT } from "./i18n/index.ts";
import { TriangleAlertIcon } from "./components/solar";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "./components/ui/popover";
import { formatBytes } from "./lib/formatBytes";
import { HintTooltip } from "./HintTooltip.tsx";
import { DeferredLoadFailedNotice } from "./DeferredLoadFailed.tsx";
import { deferredSurface } from "./deferredSurface.ts";
import { railFooterButton, railFooterIconSize } from "./shell/railFooter.ts";
import { type StrainKind, type StrainedMachine, strainedMachines, useFleetLoad } from "./hostLoad";

type WebT = ReturnType<typeof useWebT>;

// The first frame never shows the agents, so they load with the idle preload after it (surfaces.shell.ts). A chunk that
// did not load says so in their place, and the warning around it stays.
export const HostPressureAgents = deferredSurface<{ readonly machine: StrainedMachine }>(
  () => import("./HostPressureAgents.tsx").then((m) => m.HostPressureAgents),
  { failed: ({ machine, retry }) => (machine.topAgents.length === 0 ? null : <DeferredLoadFailedNotice retry={retry} />) },
);

export const RailHostPressureWarning = memo(function RailHostPressureWarning() {
  const t = useWebT();
  const { snapshot, connected } = useFleetLoad();
  const strained = strainedMachines(snapshot, connected);
  const first = strained[0];
  if (first === undefined) return null;
  const several = (snapshot?.machines.length ?? 0) > 1;
  const only = strained.length === 1 ? first : null;
  const title =
    only === null ? machinesTitle(t, strained) : kindTitle(t, only.kinds[0] ?? "cpu", several ? only.name : null);
  return (
    <Popover>
      <HintTooltip label={title} side="right">
        <PopoverTrigger
          render={
            <button
              type="button"
              aria-label={title}
              data-host-pressure={strained.map((entry) => entry.nodeId).join(" ")}
              {...railFooterButton}
              className="relative flex shrink-0 cursor-pointer items-center justify-center rounded-lg text-[var(--goat2-muted)] data-popup-open:bg-accent"
            />
          }
        >
          <TriangleAlertIcon size={railFooterIconSize} aria-hidden />
          <span aria-hidden className="absolute top-0.5 right-0.5 size-1/5 rounded-full bg-[var(--goat2-status-warn)]" />
        </PopoverTrigger>
      </HintTooltip>
      <PopoverPopup side="right" align="end" width="md" contentGrows>
        {only === null ? (
          <MachinesDetails strained={strained} />
        ) : (
          <>
            <KindExplanations kinds={only.kinds} machine={only} machineName={several ? only.name : null} />
            <HostPressureAgents machine={only} />
          </>
        )}
      </PopoverPopup>
    </Popover>
  );
});

function machinesTitle(t: WebT, strained: ReadonlyArray<StrainedMachine>): string {
  const count = strained.length;
  const groups = new Set(strained.map((entry) => entry.kinds[0] ?? "cpu"));
  if (groups.size > 1) return t("rail.hostPressure.machinesNeedAttention", { count });
  switch ([...groups][0]) {
    case "memory":
      return t("rail.hostPressure.memoryMachines", { count });
    case "disk":
      return t("rail.hostPressure.diskMachines", { count });
    case "folders":
      return t("rail.hostPressure.foldersMachines", { count });
    default:
      return t("rail.hostPressure.cpuMachines", { count });
  }
}

function kindTitle(t: WebT, kind: StrainKind, name: string | null): string {
  switch (kind) {
    case "memory":
      return name === null ? t("rail.hostPressure.memoryTitle") : t("rail.hostPressure.memoryTitleNamed", { name });
    case "disk":
      return name === null ? t("rail.hostPressure.diskTitle") : t("rail.hostPressure.diskTitleNamed", { name });
    case "cpu":
      return name === null ? t("rail.hostPressure.cpuTitle") : t("rail.hostPressure.cpuTitleNamed", { name });
    case "folders":
      return name === null
        ? t("rail.hostPressure.foldersTitle")
        : t("rail.hostPressure.foldersTitleNamed", { name });
  }
}

/** Without a single machine's reading, the disk explanation leaves out the free space. */
function kindExplanation(t: WebT, kind: StrainKind, machine: StrainedMachine | null): string {
  switch (kind) {
    case "memory":
      return t("rail.hostPressure.memoryExplanation",
      );
    case "disk":
      return machine === null
        ? t("rail.hostPressure.diskExplanation")
        : t("rail.hostPressure.diskExplanationFree",
            { free: formatBytes(machine.diskFreeBytes) },
          );
    case "cpu":
      return t("rail.hostPressure.cpuExplanation");
    case "folders":
      return t("rail.hostPressure.foldersExplanation");
  }
}

function KindExplanations(props: {
  readonly kinds: ReadonlyArray<StrainKind>;
  readonly machine: StrainedMachine | null;
  readonly machineName: string | null;
}) {
  const t = useWebT();
  return props.kinds.map((kind, index) => (
    <div key={kind} className={index === 0 ? undefined : "mt-3"}>
      <PopoverTitle>{kindTitle(t, kind, props.machineName)}</PopoverTitle>
      <p className="mt-1 text-xs text-muted-foreground">{kindExplanation(t, kind, props.machine)}</p>
      {kind === "folders" && props.machine !== null ? <FolderList folders={props.machine.folders} /> : null}
    </div>
  ));
}

/** Each folder that does not answer with the host's own hint (on a Mac: the prompt to answer or the Full Disk Access
 * grant, naming the host binary). The hint comes from the host as written. */
function FolderList(props: { readonly folders: StrainedMachine["folders"] }) {
  return (
    <ul className="mt-2 space-y-2" data-folders-not-responding="">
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
  const t = useWebT();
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
            {entry.kinds.map((kind) => kindTitle(t, kind, null)).join(" · ")}
          </p>
          {entry.folders.length > 0 ? <FolderList folders={entry.folders} /> : null}
          <HostPressureAgents machine={entry} />
        </section>
      ))}
    </>
  );
}
