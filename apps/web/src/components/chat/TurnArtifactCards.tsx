// GOAT 2 (owner 2026-12-08, lane ART-UX): the artifacts a turn created or updated, one chip each after its answer, drawn
// like the launched-thread cards (TurnThreadCards.tsx: icon tile, title, a one-line subtitle, a status at the right).
// A click opens that artifact at that version in the right panel around the timeline (a Side Chat's is its main
// thread's; the Artifacts page's panel when no thread view holds the timeline). An artifact lives on the machine that runs the thread: this host's own store, or the other
// machine's through the connected host's Pen 2 forwarding (P1-D), whose text the host checks against its SHA-256.
import { turnItemDetailRevision } from "@goat2/client/runtime/work-log/itemDetail";
import { use, useEffect, useId, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";

import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { findThreadCard } from "../../host/threadIdentity.ts";
import { useWebT } from "../../i18n/index.ts";
import { ArtifactKindIcon } from "../../artifacts/ArtifactIcons.tsx";
import { ArtifactQuickActions } from "../../artifacts/ArtifactQuickActions.tsx";
import { confirmWithDialogFallback } from "../../confirmDialog.ts";
import { findArtifact } from "../../artifacts/artifactGroups.ts";
import { internMachine, useArtifactMachineOffline } from "../../artifacts/artifactMachines.ts";
import { openInArtifacts } from "../../artifacts/navigation.ts";
import { useArtifactScopes } from "../../artifacts/useArtifacts.ts";
import { useSavedArtifact } from "../../artifacts/savedArtifacts.ts";
import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";
import { TimelineRowCtx } from "./timelineRowContext";
import { useTurnItemDetail } from "../../state/queries.ts";
import { openArtifactInThreadPanel } from "../../rightPanel/artifactPanel.ts";
import { isPanelMounted } from "../../rightPanel/mountedPanels.ts";
import { popOutArtifact } from "../../popout/surfacePopout.ts";
import { isHostedBrowserOrigin } from "../../hosted/hostedRuntime.ts";
import { usePanelThreadId } from "../../rightPanel/panelThreadContext.ts";
import { artifactOfResult, type TurnArtifactTarget } from "./turnArtifactTargets.ts";

const VISIBLE_CARDS = 3;
const KINDS = new Set(["html", "markdown", "svg", "mermaid", "chart_json", "code"]);

const NOOP_SUBSCRIBE = () => () => {};

/** The machine that runs the timeline's thread (null: this machine), as the sidebar's card names it. */
export function useThreadMachine(client: HostClient | null, threadId: string | null): MachineRef | null {
  const read = () => {
    if (!client || threadId === null) return null;
    const machine = findThreadCard(client.getSnapshot().state.cards, threadId)?.machine;
    return machine ? machine.nodeId + "\u0000" + machine.name : null;
  };
  const key = useSyncExternalStore(client ? client.subscribe : NOOP_SUBSCRIBE, read, () => null);
  if (key === null) return null;
  const [nodeId, name] = key.split("\u0000") as [string, string];
  return internMachine({ nodeId, name });
}

/**
 * The chip that shows each artifact: among this turn's chips naming one artifact (the row's own, and those whose kept
 * output named it once read), the one with the newest version; on a tie the row's own.
 */
export function artifactChipWinners(
  targets: ReadonlyArray<TurnArtifactTarget>,
  resolved: Readonly<Record<string, { readonly artifactId: string; readonly version: number }>>,
): ReadonlyMap<string, string> {
  const best = new Map<string, { readonly key: string; readonly version: number }>();
  // The row's own chips first, so a tie keeps the chip the row named (it carries the turn's merged change).
  const ordered = [...targets.filter((t) => t.artifactId !== null), ...targets.filter((t) => t.artifactId === null)];
  for (const target of ordered) {
    const named = target.artifactId !== null ? { artifactId: target.artifactId, version: target.version ?? 0 } : resolved[target.key];
    if (named === undefined) continue;
    const current = best.get(named.artifactId);
    if (current === undefined || named.version > current.version) best.set(named.artifactId, { key: target.key, version: named.version });
  }
  return new Map([...best].map(([artifactId, winner]) => [artifactId, winner.key]));
}

export function TurnArtifactCardsRow({ row }: { readonly row: Extract<MessagesTimelineRow, { kind: "artifact-cards" }> }) {
  const ctx = use(TimelineRowCtx);
  const webT = useWebT();
  const [showAll, setShowAll] = useState(false);
  // Chips logged before the host kept the artifact on the row name it once their kept output is read.
  const [resolved, setResolved] = useState<Readonly<Record<string, { readonly artifactId: string; readonly version: number }>>>({});
  const client = useOptionalHostClient();
  const threadId = ctx.threadRef ? String(ctx.threadRef.threadId) : null;
  // The thread names the machine that holds the artifact; the panel thread only says where its tab opens.
  const machine = useThreadMachine(client, threadId);
  const panelThreadId = usePanelThreadId(threadId);
  const winners = artifactChipWinners(row.targets, resolved);
  const onResolved = (key: string, artifactId: string, version: number) => {
    setResolved((current) => (current[key]?.artifactId === artifactId && current[key]?.version === version ? current : { ...current, [key]: { artifactId, version } }));
  };
  // One chip per artifact before the first three are picked, so a winner is never behind "+N more" while its
  // duplicate shows, and the count counts artifacts (review r2).
  const distinct = row.targets.filter((target) => {
    const artifactId = target.artifactId ?? resolved[target.key]?.artifactId ?? null;
    return artifactId === null || (winners.get(artifactId) ?? target.key) === target.key;
  });
  const shown = showAll ? distinct : distinct.slice(0, VISIBLE_CARDS);
  const hidden = distinct.length - shown.length;
  return (
    <div className="chat-content-lane flex flex-col gap-1.5" data-turn-artifact-cards="">
      {shown.map((target) => (
        <TurnArtifactCard key={target.key} target={target} machine={machine} panelThreadId={panelThreadId} winners={winners} onResolved={onResolved} />
      ))}
      {hidden > 0 ? (
        <div>
          <Button size="xs" variant="ghost" onClick={() => setShowAll(true)}>
            {webT("artifacts.chip.more", { count: hidden })}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function TurnArtifactCard(props: {
  readonly target: TurnArtifactTarget;
  readonly machine: MachineRef | null;
  readonly panelThreadId: string | null;
  /** Which chip shows each artifact (artifactChipWinners). */
  readonly winners: ReadonlyMap<string, string>;
  readonly onResolved: (key: string, artifactId: string, version: number) => void;
}) {
  const { target, machine, onResolved } = props;
  const ctx = use(TimelineRowCtx);
  // A create or promote logged before the host kept the artifact on the row: its kept output names it.
  const result = target.result ?? null;
  const kept = useTurnItemDetail(
    result === null
      ? null
      : {
          environmentId: ctx.activeThreadEnvironmentId,
          threadId: result.sourceThreadId,
          itemId: result.sourceItemId,
          revision: turnItemDetailRevision(result.item),
        },
    ctx.turnItemSource?.detail,
  );
  const fromKept = result === null ? null : artifactOfResult(kept.data?.item?.type === "dynamic_tool" ? kept.data.item.output : null);
  const artifactId = target.artifactId ?? fromKept?.artifactId ?? null;
  const version = target.version ?? fromKept?.version ?? null;
  const keptId = fromKept?.artifactId ?? null;
  const keptVersion = fromKept?.version ?? 0;
  // oxlint-disable-next-line goat/react-effect-budget -- Tells the row which artifact this chip's kept output named, so one artifact keeps one chip.
  useEffect(() => {
    if (result !== null && keptId !== null) onResolved(target.key, keptId, keptVersion);
  }, [result, keptId, keptVersion, target.key]);
  // Another chip of this turn shows the same artifact at a newer version: one chip per artifact.
  if (artifactId !== null && (props.winners.get(artifactId) ?? target.key) !== target.key) return null;
  return (
    <ArtifactChip
      artifactId={artifactId}
      version={version}
      title={target.title ?? fromKept?.title ?? null}
      kind={target.kind ?? fromKept?.kind ?? null}
      change={target.change}
      machine={machine}
      panelThreadId={props.panelThreadId}
      pending={result !== null && kept.isPending}
    />
  );
}

/**
 * One artifact chip: the artifact's live record (title, kind, newest version) from the feed when it is known, what the
 * turn named otherwise. Also drawn under a live visual or page the person saved as an artifact (SavedArtifactChip).
 */
export function ArtifactChip(props: {
  /** null while the turn names no artifact yet (its kept output is being read, or names none). */
  readonly artifactId: string | null;
  readonly version: number | null;
  readonly title: string | null;
  readonly kind: string | null;
  readonly change: "created" | "updated" | "saved";
  readonly machine: MachineRef | null;
  /** The thread whose right panel shows the artifact; null opens it on the Artifacts page. */
  readonly panelThreadId: string | null;
  readonly pending?: boolean;
}) {
  const { artifactId, version, machine } = props;
  const webT = useWebT();
  const client = useOptionalHostClient();
  const detailId = useId();
  const feed = useArtifactScopes(client, [machine]);
  const offline = useArtifactMachineOffline(machine);
  const record = artifactId === null ? null : findArtifact(feed, machine, artifactId);
  const title = record?.title ?? props.title ?? webT("artifacts.chip.untitled");
  const kind = record?.kind ?? props.kind ?? null;
  const kindLabel = kind !== null && KINDS.has(kind) ? webT(("artifacts.kind." + kind) as "artifacts.kind.html") : webT("artifacts.kind.code");
  const machineName = machine ? machine.name || machine.nodeId : null;
  const latest = record?.latestVersion ?? null;
  const detail =
    artifactId === null
      ? props.pending === true
        ? webT("artifacts.chip.finding")
        : webT("artifacts.chip.unknown")
      : [
          kindLabel,
          version !== null ? webT("artifacts.viewer.version", { version }) : null,
          latest !== null && version !== null && latest > version ? webT("artifacts.chip.newer", { version: latest }) : null,
          machineName,
        ].filter((part): part is string => part !== null).join(" · ");
  // PHIL-02/03: the status is muted text only. No green, blue or gray dot rides along with it.
  const statusLabel = offline
    ? webT("artifacts.chip.offline")
    : props.change === "updated"
      ? webT("artifacts.chip.updated")
      : webT(props.change === "saved" ? "artifacts.chip.saved" : "artifacts.chip.created");
  const content = (
    <>
      <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted/60 text-secondary-label">
        <ArtifactKindIcon kind={kind ?? "code"} size={16} />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm font-medium text-foreground" data-artifact-chip-title="">{title}</span>
        <span id={detailId} className="truncate text-xs text-muted-foreground" data-artifact-chip-detail="">
          {detail}
        </span>
      </span>
      <span className="inline-flex shrink-0 items-center text-xs text-muted-foreground" data-artifact-chip-status="">
        {statusLabel}
      </span>
    </>
  );
  const className = "flex w-full min-w-0 items-center gap-3 rounded-lg border border-border/60 px-3 py-2 text-left";
  if (artifactId === null) {
    return <div className={className} data-artifact-chip="" data-artifact-chip-pending="">{content}</div>;
  }
  const open = () => openArtifactWhereThePersonIs({ artifactId, machine, title, version }, props.panelThreadId);
  return (
    <div className="artifact-list-select-row">
    <button
      type="button"
      data-artifact-chip={artifactId}
      data-artifact-chip-version={version ?? undefined}
      aria-label={webT("artifacts.chip.open", { title, status: statusLabel })}
      aria-describedby={detailId}
      onClick={open}
      className={cn(className, "cursor-pointer hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring")}
    >
      {content}
    </button>
    {client && record ? <ArtifactQuickActions client={client} artifact={record} machine={machine} confirmDelete={confirmWithDialogFallback} /> : null}
    </div>
  );
}

/** The panel thread's right panel (that version), or a new tab while no layout draws it; without one, the Artifacts page. */
export function openArtifactWhereThePersonIs(
  tab: { readonly artifactId: string; readonly machine: MachineRef | null; readonly title: string; readonly version: number | null },
  panelThreadId: string | null,
) {
  if (panelThreadId !== null) openArtifactFromLink(tab, panelThreadId);
  else openInArtifacts(tab);
}

/** A link's artifact: the panel around the message when a layout on this page draws it, else a new tab. Hosted web keeps
 *  its sign-in in the page (hosted/hostedAuth.ts), which a new tab would not have: it shows the Artifacts page instead. */
export function openArtifactFromLink(tab: Parameters<typeof openArtifactWhereThePersonIs>[0], panelThreadId: string | null): void {
  if (panelThreadId !== null && isPanelMounted(panelThreadId)) openArtifactInThreadPanel(panelThreadId, tab);
  else if (!isHostedBrowserOrigin() || !openInArtifacts(tab)) void popOutArtifact({ artifactId: tab.artifactId, machineId: tab.machine?.nodeId ?? null, version: tab.version });
}

/** The chip under a live visual or page the person saved as an artifact (artifacts/savedArtifacts.ts). */
export function SavedArtifactChip(props: { readonly threadId: string | null; readonly sourceKey: string }) {
  const saved = useSavedArtifact(props.threadId, props.sourceKey);
  const panelThreadId = usePanelThreadId(props.threadId);
  if (saved === null) return null;
  return (
    <div className="mt-1.5 flex flex-col" data-saved-artifact-chip="">
      <ArtifactChip
        artifactId={saved.artifactId}
        version={saved.version}
        title={saved.title}
        kind={saved.kind}
        change="saved"
        machine={saved.machine}
        panelThreadId={panelThreadId}
      />
    </div>
  );
}
