import { HostErrorText } from "../../i18n/HostErrorText";
import type { MemoryStatusSnapshot } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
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
  readonly compacting?: boolean | undefined;
  readonly rebuildingIndex?: boolean | undefined;
  readonly syncNotice: string | null;
  readonly compactMessage?: string | null | undefined;
  readonly actionError: string | null;
  readonly onToggleSync: (next: boolean) => void;
  readonly onSyncNow: () => void;
  readonly onCompact?: (() => void) | undefined;
  readonly onRebuildIndex?: (() => void) | undefined;
  readonly onOpenConflicts: () => void;
  readonly canEnablePeerSync?: ((nodeId: string) => boolean) | undefined;
  readonly enablingPeerNodeId?: string | null | undefined;
  readonly onEnablePeerSync?: ((nodeId: string) => void) | undefined;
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
        ...text(12, INK, 600),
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
  compacting = false,
  rebuildingIndex = false,
  syncNotice,
  compactMessage = null,
  actionError,
  onToggleSync,
  onSyncNow,
  onCompact,
  onRebuildIndex,
  onOpenConflicts,
  canEnablePeerSync,
  enablingPeerNodeId = null,
  onEnablePeerSync,
}: MemorySyncPanelProps) {
  const webT = useWebT();
  const peerRows = derivePeerRows(status.sync.peers, nowMs);
  const indexInfo = describeIndexState(status.indexState, status.indexError);
  const updatedLabel = formatRelativeMemoryTime(status.updatedAt, nowMs);
  const showActionButtons = status.syncEnabled || Boolean(onCompact) || Boolean(onRebuildIndex);
  const showFooter =
    showActionButtons ||
    indexInfo.isBuilding ||
    indexInfo.isError ||
    Boolean(syncNotice) ||
    Boolean(compactMessage) ||
    Boolean(actionError);

  return (
    <section
      aria-label={webT("settings.memory.sync.title")}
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
          <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>
            {webT("settings.memory.sync.title")}
          </h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>
            {webT("settings.memory.sync.subtitle")}
          </p>
        </div>
        <Toggle
          label={webT("settings.memory.sync.toggleLabel")}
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
          <span style={{ ...text(12, "var(--goat2-status-warn, #C27A0E)", 500), fontVariantNumeric: "tabular-nums" }}>
            {status.conflictCount === 1
              ? webT("settings.memory.file.conflictOne")
              : webT("settings.memory.file.conflictOther", { count: status.conflictCount })}
          </span>
          <Button onClick={onOpenConflicts}>
            {webT("settings.memory.sync.reviewConflicts", { count: status.conflictCount })}
          </Button>
        </div>
      ) : null}

      {status.syncEnabled ? (
        <>
          <div
            data-memory-this-device=""
            style={{
              display: "grid",
              gridTemplateColumns: "minmax(120px, auto) 1fr",
              rowGap: 6,
              columnGap: 14,
              borderTop: `1px solid ${LINE}`,
              paddingTop: 12,
            }}
          >
            <span style={text(12, FAINT)}>{webT("settings.memory.sync.thisDevice")}</span>
            <code
              style={{
                ...text(12, INK, 500),
                fontFamily: "var(--font-mono, ui-monospace, monospace)",
                overflowWrap: "anywhere",
              }}
            >
              {status.deviceId}
            </code>

            <span style={text(12, FAINT)}>{webT("settings.memory.sync.statusUpdated")}</span>
            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
              {updatedLabel}
            </span>

            <span style={text(12, FAINT)}>{webT("settings.memory.sync.pendingTombstones")}</span>
            <span
              data-memory-pending-tombstones=""
              style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}
            >
              {status.tombstoneCount}
            </span>

            {status.sync.snapshotNeeded ? (
              <>
                <span style={text(12, FAINT)}>{webT("settings.memory.sync.refresh")}</span>
                <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 500)}>
                  {webT("settings.memory.sync.fullRefreshNeeded")}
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
              {webT("settings.memory.sync.pairedDevices")}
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
                    <th style={{ textAlign: "left", padding: "6px 8px 6px 0", borderBottom: `1px solid ${LINE}`, ...text(12, FAINT, 600) }}>
                      {webT("settings.memory.sync.columnDevice")}
                    </th>
                    <th style={{ textAlign: "left", padding: "6px 8px", borderBottom: `1px solid ${LINE}`, ...text(12, FAINT, 600) }}>
                      {webT("settings.memory.sync.columnStatus")}
                    </th>
                    <th style={{ textAlign: "left", padding: "6px 8px", borderBottom: `1px solid ${LINE}`, ...text(12, FAINT, 600) }}>
                      {webT("settings.memory.sync.columnDetails")}
                    </th>
                    <th style={{ textAlign: "right", padding: "6px 0 6px 8px", borderBottom: `1px solid ${LINE}`, ...text(12, FAINT, 600) }}>
                      {webT("settings.memory.sync.columnLastSynced")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {peerRows.length === 0 ? (
                    <tr>
                      <td colSpan={4} style={{ padding: "10px 0", ...text(12, MUTED) }}>
                        {webT("settings.memory.sync.noPeers")}
                      </td>
                    </tr>
                  ) : (
                    peerRows.map((peer) => {
                      const peerNodeId = peer.nodeId;
                      return (
                      <tr key={peer.key} data-memory-peer-row={peer.deviceId}>
                        <td style={{ padding: "9px 8px 9px 0", borderBottom: `1px solid ${LINE}`, verticalAlign: "top" }}>
                          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                            <span style={text(12, INK, 500)}>{peer.name}</span>
                            <code
                              style={{
                                ...text(12, FAINT),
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
                          <div style={{ display: "flex", flexDirection: "column", gap: 6, alignItems: "flex-start" }}>
                            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                              {peer.syncSummary}
                            </span>
                            {peer.remoteDisabled && peerNodeId && onEnablePeerSync && canEnablePeerSync?.(peerNodeId) ? (
                              <span data-memory-peer-enable-sync={peer.deviceId}>
                                <Button
                                  disabled={disconnected || enablingPeerNodeId !== null}
                                  onClick={() => onEnablePeerSync(peerNodeId)}
                                >
                                  {enablingPeerNodeId === peerNodeId
                                    ? webT("settings.memory.sync.enablingRemoteSync")
                                    : webT("settings.memory.sync.enableRemoteSync")}
                                </Button>
                              </span>
                            ) : null}
                            {peer.errorText ? (
                              <span style={text(12, "var(--goat2-danger, #D83A3A)")}>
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
                          <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                            {peer.lastSyncLabel}
                          </span>
                        </td>
                      </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>
          </div>
        </>
      ) : (
        <div
          role="status"
          data-memory-sync-disabled-hint=""
          style={{
            borderTop: `1px solid ${LINE}`,
            paddingTop: 12,
            ...text(12, MUTED),
          }}
        >
          {webT("settings.memory.sync.disabledHint")}
        </div>
      )}

      {showFooter ? (
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 10,
            borderTop: `1px solid ${LINE}`,
            paddingTop: 12,
          }}
        >
          {showActionButtons ? (
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {status.syncEnabled ? (
                <Button disabled={syncing || disconnected} onClick={onSyncNow}>
                  {syncing
                    ? webT("settings.memory.sync.syncing")
                    : webT("settings.memory.sync.syncNow")}
                </Button>
              ) : null}
              {onCompact ? (
                <Button disabled={compacting || disconnected} onClick={onCompact}>
                  {compacting
                    ? webT("settings.memory.config.compacting")
                    : webT("settings.memory.config.compact")}
                </Button>
              ) : null}
              {onRebuildIndex ? (
                <Button
                  disabled={rebuildingIndex || indexInfo.isBuilding || disconnected}
                  onClick={onRebuildIndex}
                >
                  {rebuildingIndex || indexInfo.isBuilding
                    ? webT("settings.memory.config.semanticRebuilding")
                    : webT("settings.memory.config.semanticRebuild")}
                </Button>
              ) : null}
            </div>
          ) : null}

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
              <span style={text(12, INK, 500)}>
                {webT("settings.memory.config.semanticRebuilding")}
              </span>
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
              {indexInfo.errorText ?? webT("settings.memory.sync.rebuildNeeded")}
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
              style={{
                ...text(12, "var(--goat2-status-ready, #1F9D55)", 500),
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {compactMessage}
            </div>
          ) : null}

          {actionError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              <HostErrorText message={actionError} />
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
