// GOAT Artifacts P1-D: a project's collapsible "Artifacts (N)" row in the thread sidebar's Projects view. It lists this
// machine's artifacts of the project's member projects and other machines' artifacts made by threads the group shows,
// newest first. A row opens the artifact in the active thread's right panel, or in the Artifacts page's own right panel
// when no thread is open (ART-UX). Collapsed by default, remembered per project group like the groups themselves.
import { useState } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { ArtifactsFeed } from "../../../../host/artifacts.ts";
import { useArtifactScopes } from "../../../../artifacts/useArtifacts.ts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { useWebT } from "../../../../i18n/index.ts";
import { ArtifactKindIcon, ArtifactsIcon, ArtifactStarIcon } from "../../../../artifacts/ArtifactIcons.tsx";
import { ArtifactQuickActions } from "../../../../artifacts/ArtifactQuickActions.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { openArtifactsStudio, openInArtifacts } from "../../../../artifacts/navigation.ts";
import { ChevronRightIcon } from "../../../components/solar/index.tsx";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

// The machines the listed threads run on (null first: this machine), once per card map.
const artifactMachineCache = new WeakMap<object, ReadonlyArray<MachineRef | null>>();
function artifactMachinesOf(cards: Readonly<Record<string, { readonly machine?: MachineRef | null | undefined }>>): ReadonlyArray<MachineRef | null> {
  const hit = artifactMachineCache.get(cards);
  if (hit) return hit;
  const byNode = new Map<string, MachineRef>();
  for (const card of Object.values(cards)) {
    const machine = (card as { readonly machine?: MachineRef | null | undefined }).machine;
    if (machine && !byNode.has(machine.nodeId)) byNode.set(machine.nodeId, machine);
  }
  const machines = [null, ...[...byNode.values()].sort((a, b) => a.nodeId.localeCompare(b.nodeId))];
  artifactMachineCache.set(cards, machines);
  return machines;
}

/** This machine's artifacts and those of every machine a listed thread runs on, live while the sidebar shows. */
export function useSidebarArtifactFeed(client: HostClient | null, cards: Readonly<Record<string, { readonly machine?: MachineRef | null | undefined }>>): ArtifactsFeed {
  return useArtifactScopes(client, artifactMachinesOf(cards));
}

const OPEN_STORAGE_KEY = "goat2:sidebar:open-project-artifacts";

function readOpen(): ReadonlySet<string> {
  try {
    const raw = window.localStorage.getItem(OPEN_STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

function writeOpen(open: ReadonlySet<string>) {
  try {
    if (open.size === 0) window.localStorage.removeItem(OPEN_STORAGE_KEY);
    else window.localStorage.setItem(OPEN_STORAGE_KEY, JSON.stringify([...open]));
  } catch {
    // Storage can be unavailable (private windows); the row still opens for this session.
  }
}

export interface SidebarArtifactEntry {
  readonly artifact: ArtifactRecord;
  readonly machine: MachineRef | null;
}

/** Opens an artifact where the person is: the active thread's right panel, else the Artifacts destination. */
export function openSidebarArtifact(entry: SidebarArtifactEntry, activeThreadId: string | null) {
  if (activeThreadId) {
    useRightPanelStore.getState().openArtifact(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(activeThreadId)), {
      artifactId: entry.artifact.artifactId,
      machine: entry.machine,
      title: entry.artifact.title,
    });
    return;
  }
  openInArtifacts({ artifactId: entry.artifact.artifactId, machine: entry.machine, title: entry.artifact.title });
}

export function SidebarProjectArtifacts(props: {
  readonly groupKey: string;
  readonly entries: readonly SidebarArtifactEntry[];
  readonly activeThreadId: string | null;
}) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const [openKeys, setOpenKeys] = useState<ReadonlySet<string>>(() => (typeof window === "undefined" ? new Set() : readOpen()));
  if (props.entries.length === 0) return null;
  const open = openKeys.has(props.groupKey);
  const toggle = () => {
    setOpenKeys((current) => {
      const next = new Set(current);
      if (next.has(props.groupKey)) next.delete(props.groupKey); else next.add(props.groupKey);
      writeOpen(next);
      return next;
    });
  };
  return (
    <li className="mx-0.5 list-none" data-project-artifacts={props.groupKey}>
      <button
        type="button"
        aria-expanded={open}
        data-project-artifacts-toggle={props.groupKey}
        onClick={toggle}
        className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <ChevronRightIcon aria-hidden="true" className={"size-3 shrink-0 " + (open ? "rotate-90" : "")} />
        <ArtifactsIcon size={12} />
        <span className="min-w-0 flex-1 truncate tabular-nums">{webT("artifacts.sidebar.section", { count: props.entries.length })}</span>
      </button>
      {open ? (
        <ul role="presentation" className="flex flex-col gap-px pl-4">
          {props.entries.slice(0, 5).map((entry) => (
            <li key={(entry.machine?.nodeId ?? "") + ":" + entry.artifact.artifactId} className="artifact-list-select-row list-none">
              <button
                type="button"
                data-sidebar-artifact={entry.artifact.artifactId}
                onClick={() => openSidebarArtifact(entry, props.activeThreadId)}
                className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs text-sidebar-foreground/90 hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
              >
                <span className="shrink-0 text-sidebar-muted-foreground"><ArtifactKindIcon kind={entry.artifact.kind} size={12} /></span>
                <span className="min-w-0 flex-1 truncate">{entry.artifact.title}</span>
                {entry.artifact.starred ? <span className="artifact-star-indicator" data-artifact-star-indicator=""><ArtifactStarIcon filled size={12} /></span> : null}
                <span className="shrink-0 tabular-nums text-sidebar-muted-foreground">{webT("artifacts.viewer.version", { version: entry.artifact.latestVersion })}</span>
              </button>
              {client ? <ArtifactQuickActions client={client} artifact={entry.artifact} machine={entry.machine} confirmDelete={confirmWithDialogFallback} /> : null}
            </li>
          ))}
          {props.entries.length > 5 ? <li><button type="button" data-sidebar-artifacts-all="" className="flex h-7 w-full cursor-pointer items-center rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent" onClick={openArtifactsStudio}>{webT("artifacts.sidebar.viewAll", { count: props.entries.length })}</button></li> : null}
        </ul>
      ) : null}
    </li>
  );
}
