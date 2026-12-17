import { useSyncExternalStore } from "react";
import { resolveDefaultExecutionMachine, type ResolvedExecutionMachine } from "@goat2/client";
import type { MachineRef } from "@goat2/contracts-rs";
import "./executionMachine.css";
import { findLocalFleetMachine } from "./fleet/localMachine.ts";
import { useFleetFeed } from "./fleet/useFleetFeed.ts";
import { useClient } from "./host/HostProvider.tsx";
import { useHostSettingsFeed } from "./hostSettingsFeed.ts";
import { useWebT } from "./i18n/index.ts";
import { useLastExecutionMachine } from "./lastExecutionMachine.ts";
import { newThreadMachineRows } from "./newThreadMachines.ts";

// Connection watchers run synchronously. The general host selector batches notifications
// to the next animation frame, leaving a window for a click after a fast reconnect.
function useAwaitingSnapshot(field: "fleetAwaitingSnapshot" | "settingsAwaitingSnapshot") {
  const client = useClient();
  return useSyncExternalStore(client.subscribeConnection ?? client.subscribe, () => client[field]);
}

export function useExecutionFleet() {
  const t = useWebT();
  const feed = useFleetFeed();
  const awaiting = useAwaitingSnapshot("fleetAwaitingSnapshot");
  const snapshot = feed.live && !awaiting && !feed.unavailable ? feed.snapshot : null;
  const local = findLocalFleetMachine(snapshot)?.status.machine;
  const localNodeId = local?.nodeId ?? null;
  const localName = local?.name.trim() || t("newThread.thisMachine");
  const rows = newThreadMachineRows(snapshot, feed.live, localNodeId, t("newThread.thisMachine"));
  const machines = rows.flatMap(({ machine, name, available }) => machine
    ? [{ nodeId: machine.nodeId, name, available }]
    : localNodeId ? [{ nodeId: localNodeId, name: localName, available }] : []);
  const hubNodeId = snapshot?.home?.nodeId ?? snapshot?.controlPlane?.homeNodeId ?? null;
  return { localNodeId, localName, hubNodeId, fleetKnown: snapshot !== null, machines, rows };
}

/** Launches always read the connected host, independent of the last Settings page's scope. */
export function useExecutionMachine(picked?: MachineRef | null) {
  const fleet = useExecutionFleet();
  const awaiting = useAwaitingSnapshot("settingsAwaitingSnapshot");
  const { liveSettings, status, settingsReadIssue } = useHostSettingsFeed({ localOnly: true });
  const lastUsedNodeId = useLastExecutionMachine();
  // A manual choice is a concrete node, never a preference such as "last" or "hub". Keep its
  // identity across fleet updates, even when the host's default has since recovered.
  if (picked !== undefined) {
    const row = fleet.rows.find(item => item.machine?.nodeId === picked?.nodeId);
    const resolved: ResolvedExecutionMachine = !picked ? { kind: "local", source: "machine" }
      : !fleet.fleetKnown ? { kind: "pending", source: "machine" }
      : row?.available ? { kind: "remote", source: "machine", nodeId: picked.nodeId, name: row.name }
      : { kind: "unavailable", source: "machine", nodeId: picked.nodeId, name: row?.name ?? picked.name, reason: row ? "offline" : "removed" };
    return { ...fleet, resolved };
  }
  const resolved = resolveDefaultExecutionMachine({
    ...fleet, setting: liveSettings?.defaultExecutionMachine, settingsKnown: status === "live" && !awaiting &&
      (settingsReadIssue === null || settingsReadIssue.kind === "mcp_servers"),
    lastUsedNodeId,
  });
  return { ...fleet, resolved };
}

export function ExecutionMachineNotice({ resolved, onLocal, onChoose }: {
  resolved: ResolvedExecutionMachine;
  onLocal: () => void;
  onChoose: () => void;
}) {
  const t = useWebT();
  if (resolved.kind !== "pending" && resolved.kind !== "unavailable") return null;
  const reason = resolved.kind === "pending" ? t("app.executionMachine.pending")
    : t(resolved.reason === "offline" ? "app.executionMachine.offlineReason" : "app.executionMachine.removedReason",
      { machine: resolved.name ?? resolved.nodeId });
  return <span role="status" className="goat-machine-notice">
    <span className="break-all">{reason}</span>
    <button type="button" className="goat-machine-action" onClick={onLocal}>{t("app.executionMachine.useLocal")}</button>
    <button type="button" className="goat-machine-action" onClick={onChoose}>{t("app.executionMachine.choose")}</button>
  </span>;
}
