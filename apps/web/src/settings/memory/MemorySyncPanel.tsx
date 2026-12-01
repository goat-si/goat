import type { MemoryStatusSnapshot } from "../../host/memory.ts";
import { Button, FAINT, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import {
  derivePeerRows,
  describeIndexState,
  formatRelativeMemoryTime,
  type MemoryPeerDisplay,
} from "./memoryViewModel.ts";

export interface MemorySyncPanelProps {
  readonly status: MemoryStatusSnapshot;
  readonly nowMs?: number | undefined;
  readonly disconnected?: boolean | undefined;
  readonly toggleSaving: boolean;
  readonly syncing: boolean;
  readonly compacting: boolean;
  readonly rebuildingIndex: boolean;
  readonly syncNotice: string | null;
  readonly compactMessage: string | null;
  readonly actionError: string | null;
  readonly onToggleSync: (next: boolean) => void;
  readonly onSyncNow: () => void;
  readonly onCompact: () => void;
  readonly onRebuildIndex: () => void;
  readonly onOpenConflicts: () => void;
}

function peerToneColor(tone: MemoryPeerDisplay["tone"]): string {
  switch (tone) {
    case "ok":
      return "var(--goat2-status-ready, #1F9D55)";
    case "warn":
      return "var(--goat2-status-warn, #C27A0E)";
    case "danger":
      return "var(--goat2-danger, #D83A3A)";
    default:
      return MUTED;
  }
}

function PeerStatusBadge({ peer }: { readonly peer: MemoryPeerDisplay }) {
  const dotColor = peerToneColor(peer.tone);
  return (
    <span
      data-memory-peer-state={peer.state}
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 999,
        padding: "2px 9px",
        ...text(11, INK, 600),
        whiteSpace: "nowrap",
      }}
    >
      <span
        aria-hidden="true"
        style={{
          width: 6,
          height: 6,
          borderRadius: 999,
          backgroundColor: dotColor,
          flexShrink: 0,
        }}
      />
      {peer.stateLabel}
    </span>
  );
}

export function MemorySyncPanel({
  status,
  nowMs,
  disconnected = false,
  toggleSaving,
  syncing,
  compacting,
  rebuildingIndex,
  syncNotice,
  compactMessage,
  actionError,
  onToggleSync,
  onSyncNow,
  onCompact,
  onRebuildIndex,
  onOpenConflicts,
}: MemorySyncPanelProps) {
  const peerRows = derivePeerRows(status.sync.peers, nowMs);
  const indexInfo = describeIndexState(status.indexState, status.indexError);
  const updatedLabel = formatRelativeMemoryTime(status.updatedAt, nowMs);

  return (
    <section
      aria-label="Sync across your devices"
      data-memory-sync-card=""
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
        padding: "16px 18px",
        display: "flex",
        flexDirection: "column",
        gap: 14,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Sync across your devices</h2>
          <p style={{ ...text(12, MUTED), margin: 0 }}>
            Copies memory to your other GOAT devices over your private mesh. Thread notes stay on each device.
          </p>
        </div>
        <Toggle
          label="Sync across your devices"
          on={status.syncEnabled}
          disabled={toggleSaving || disconnected}
          onChange={onToggleSync}
        />
      </div>

      {status.conflictCount > 0 ? (
        <div
          role="status"
          data-memory-conflicts-alert=""
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-status-warn, #C27A0E)",
            borderRadius: 8,
            padding: "10px 12px",
          }}
        >
          <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
            {status.conflictCount === 1
              ? "1 file has conflicting edits across devices."
              : `${status.conflictCount} files have conflicting edits across devices.`}
          </span>
          <Button onClick={onOpenConflicts}>
            Review conflicts ({status.conflictCount})
          </Button>
        </div>
      ) : null}

      {status.syncEnabled ? (
        <>
          <div
            data-memory-this-device=""
            style={{
              display: "grid",
              gridTemplateColumns: "minmax(110px, auto) 1fr",
              rowGap: 6,
              columnGap: 14,
              borderTop: `1px solid ${LINE}`,
              paddingTop: 12,
            }}
          >
            <span style={text(12, FAINT)}>This device</span>
            <code
              style={{
                ...text(12, INK, 500),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                overflowWrap: "anywhere",
              }}
            >
              {status.deviceId}
            </code>

            <span style={text(12, FAINT)}>Status updated</span>
            <span style={text(12, MUTED)}>{updatedLabel}</span>

            {status.sync.snapshotNeeded ? (
              <>
                <span style={text(12, FAINT)}>Sync refresh</span>
                <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
                  A full refresh is needed for one or more devices.
                </span>
              </>
            ) : null}
          </div>

          <div
            style={{
              borderTop: `1px solid ${LINE}`,
              paddingTop: 12,
              display: "flex",
              flexDirection: "column",
              gap: 8,
            }}
          >
            <div style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
              Paired devices
            </div>

            <div style={{ overflowX: "auto" }}>
              <table
                data-memory-peers-table=""
                style={{
                  width: "100%",
                  borderCollapse: "collapse",
                  ...text(12, INK),
                }}
              >
                <thead>
                  <tr>
                    <th style={{ textAlign: "left", padding: "6px 8px 6px 0", borderBottom: `1px solid ${LINE}`, ...text(11, FAINT, 600) }}>
                      Device
                    </th>
                    <th style={{ textAlign: "left", padding: "6px 8px", borderBottom: `1px solid ${LINE}`, ...text(11, FAINT, 600) }}>
                      Status
                    </th>
                    <th style={{ textAlign: "left", padding: "6px 8px", borderBottom: `1px solid ${LINE}`, ...text(11, FAINT, 600) }}>
                      Details
                    </th>
                    <th style={{ textAlign: "right", padding: "6px 0 6px 8px", borderBottom: `1px solid ${LINE}`, ...text(11, FAINT, 600) }}>
                      Last synced
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {peerRows.length === 0 ? (
                    <tr>
                      <td colSpan={4} style={{ padding: "10px 0", ...text(12, MUTED) }}>
                        No other devices are paired yet.
                      </td>
                    </tr>
                  ) : (
                    peerRows.map((peer) => (
                      <tr key={peer.key} data-memory-peer-row={peer.deviceId}>
                        <td style={{ padding: "9px 8px 9px 0", borderBottom: `1px solid ${LINE}`, verticalAlign: "top" }}>
                          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                            <span style={text(12, INK, 500)}>{peer.name}</span>
                            <code
                              style={{
                                ...text(11, FAINT),
                                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                              }}
                            >
                              {peer.deviceId}
                            </code>
                          </div>
                        </td>
                        <td style={{ padding: "9px 8px", borderBottom: `1px solid ${LINE}`, verticalAlign: "top" }}>
                          <PeerStatusBadge peer={peer} />
                        </td>
                        <td style={{ padding: "9px 8px", borderBottom: `1px solid ${LINE}`, verticalAlign: "top" }}>
                          <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                            <span style={text(12, MUTED)}>{peer.syncSummary}</span>
                            {peer.errorText ? (
                              <span style={text(11, "var(--goat2-danger, #D83A3A)")}>
                                {peer.errorText}
                              </span>
                            ) : null}
                          </div>
                        </td>
                        <td
                          style={{
                            padding: "9px 0 9px 8px",
                            borderBottom: `1px solid ${LINE}`,
                            verticalAlign: "top",
                            textAlign: "right",
                            whiteSpace: "nowrap",
                          }}
                        >
                          <span style={text(12, FAINT)}>{peer.lastSyncLabel}</span>
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </>
      ) : null}

      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 10,
          borderTop: `1px solid ${LINE}`,
          paddingTop: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          {status.syncEnabled ? (
            <Button disabled={syncing || disconnected} onClick={onSyncNow}>
              {syncing ? "Syncing…" : "Sync now"}
            </Button>
          ) : null}
          <Button disabled={compacting || disconnected} onClick={onCompact}>
            {compacting ? "Compacting…" : "Compact"}
          </Button>
          <Button disabled={rebuildingIndex || indexInfo.isBuilding || disconnected} onClick={onRebuildIndex}>
            {rebuildingIndex || indexInfo.isBuilding ? "Rebuilding index…" : "Rebuild search index"}
          </Button>
        </div>

        {indexInfo.isBuilding ? (
          <div
            role="status"
            data-memory-index-progress=""
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 8,
              padding: "8px 10px",
            }}
          >
            <span style={text(12, INK, 500)}>Building search index…</span>
          </div>
        ) : null}

        {indexInfo.isError ? (
          <div
            role="alert"
            data-memory-index-error=""
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              border: "1px solid var(--goat2-danger, #D83A3A)",
              borderRadius: 8,
              padding: "8px 10px",
              ...text(12, "var(--goat2-danger, #D83A3A)", 500),
            }}
          >
            {indexInfo.errorText ?? "Search index needs to be rebuilt."}
          </div>
        ) : null}

        {syncNotice ? (
          <div role="status" data-memory-sync-notice="" style={text(12, MUTED)}>
            {syncNotice}
          </div>
        ) : null}

        {compactMessage ? (
          <div
            role="status"
            data-memory-compact-notice=""
            style={text(12, "var(--goat2-status-ready, #1F9D55)", 500)}
          >
            {compactMessage}
          </div>
        ) : null}

        {actionError ? (
          <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
            {actionError}
          </div>
        ) : null}
      </div>
    </section>
  );
}
