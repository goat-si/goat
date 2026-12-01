// Unified Allowed Apps & Revoke card for Settings > Computer use (C5-47).
// Strictly gated on `host_status.computerUseApps`: sends zero commands when false/null,
// scans a bounded window of recent conversations (plus an optional thread selector),
// and revokes per-thread Always-allow grants via `revoke_computer_use_app`.
import { useEffect, useRef, useState } from "react";
import type { ComputerUseApp, ThreadCard, ThreadId } from "@goat2/contracts-rs";
import { readComputerUseApps, revokeComputerUseApp } from "../host/computerUseApps.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";

const MAX_AUTO_SCAN_THREADS = 12;

interface ThreadAppsEntry {
  readonly threadId: ThreadId;
  readonly title: string;
  readonly apps: ReadonlyArray<ComputerUseApp>;
}

const cardStyle = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
  padding: "16px 18px",
  display: "flex",
  flexDirection: "column",
  gap: 12,
} as const;

const secondaryButtonStyle = {
  background: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  borderRadius: 6,
  cursor: "pointer",
  padding: "4px 10px",
  ...text(12, INK, 500),
} as const;

const dangerButtonStyle = {
  background: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: 6,
  cursor: "pointer",
  padding: "4px 10px",
  ...text(12, "var(--goat2-danger, #D83A3A)", 500),
} as const;

function threadLabel(card: ThreadCard): string {
  const title = card.title.trim();
  return title.length > 0 ? title : card.id;
}

export function ComputerUseAllowedAppsCard({
  onOpenThread,
}: {
  readonly onOpenThread?: (threadId: ThreadId) => void;
}) {
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards);
  const [capability, setCapability] = useState<boolean | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [entries, setEntries] = useState<ReadonlyArray<ThreadAppsEntry>>([]);
  const [selectedExtraThreadId, setSelectedExtraThreadId] = useState<string>("");
  const [reloadNonce, setReloadNonce] = useState(0);
  const [revokingKey, setRevokingKey] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const loadSeqRef = useRef(0);
  const capabilityRef = useRef<boolean | null>(capability);
  const inFlightRevokeRef = useRef(new Set<string>());
  capabilityRef.current = capability;

  // oxlint-disable-next-line goat/react-effect-budget -- Tracks unmount so late async C5-47 replies never write state after teardown.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external HostClient host_status.computerUseApps capability feed.
  useEffect(() => client.watchComputerUseAppsCapability(setCapability), [client]);

  const sortedCards = Object.values(cards)
    .filter((card) => card.archivedAt === null && card.machine == null)
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const autoScanCards = sortedCards.slice(0, MAX_AUTO_SCAN_THREADS);
  const extraCard =
    selectedExtraThreadId.length > 0 && !autoScanCards.some((card) => card.id === selectedExtraThreadId)
      ? sortedCards.find((card) => card.id === selectedExtraThreadId) ?? null
      : null;
  const targetCards = extraCard ? [extraCard, ...autoScanCards] : autoScanCards;
  const targetKey = targetCards.map((card) => card.id).sort().join("|");

  // oxlint-disable-next-line goat/react-effect-budget -- Loads per-thread Always-allow apps via C5-47 when capability or target thread set changes.
  useEffect(() => {
    const seq = ++loadSeqRef.current;
    if (capability !== true) {
      setLoading(false);
      setLoadError(null);
      setRevokeError(null);
      setSelectedExtraThreadId("");
      setEntries([]);
      return;
    }
    if (targetCards.length === 0) {
      setLoading(false);
      setLoadError(null);
      setEntries([]);
      return;
    }

    let cancelled = false;
    setLoading(true);
    setLoadError(null);

    const snapshotTargets = targetCards.map((card) => ({ id: card.id, title: threadLabel(card) }));
    void Promise.all(
      snapshotTargets.map(async (target) => {
        try {
          const result = await readComputerUseApps(true, target.id, (body) => client.command(body));
          if (result === null || result.apps.length === 0) return { ok: true as const, entry: null };
          return {
            ok: true as const,
            entry: { threadId: target.id, title: target.title, apps: result.apps },
          };
        } catch (err: unknown) {
          return {
            ok: false as const,
            error: err instanceof Error ? err.message : "Could not load approved apps.",
          };
        }
      }),
    ).then((results) => {
      if (cancelled || !mountedRef.current || loadSeqRef.current !== seq) return;
      const nextEntries: ThreadAppsEntry[] = [];
      let firstError: string | null = null;
      for (const item of results) {
        if (item.ok) {
          if (item.entry !== null) nextEntries.push(item.entry);
        } else if (firstError === null) {
          firstError = item.error;
        }
      }
      setEntries(nextEntries);
      setLoadError(firstError);
      setLoading(false);
    });

    return () => {
      cancelled = true;
    };
  }, [capability, client, reloadNonce, targetKey]);

  const handleRevoke = async (threadId: ThreadId, app: string) => {
    const key = `${threadId}\0${app}`;
    if (capabilityRef.current !== true || inFlightRevokeRef.current.size > 0) return;
    const startedSeq = loadSeqRef.current;
    inFlightRevokeRef.current.add(key);
    setRevokingKey(key);
    setRevokeError(null);
    try {
      const updated = await revokeComputerUseApp(true, threadId, app, (body, id) =>
        id === undefined ? client.command(body) : client.command(body, id),
      );
      if (!mountedRef.current || capabilityRef.current !== true || loadSeqRef.current !== startedSeq) {
        return;
      }
      loadSeqRef.current += 1;
      setLoading(false);
      setEntries((prev) =>
        prev
          .map((entry) =>
            entry.threadId === threadId ? { ...entry, apps: updated.apps } : entry,
          )
          .filter((entry) => entry.apps.length > 0),
      );
    } catch (err: unknown) {
      if (!mountedRef.current || loadSeqRef.current !== startedSeq) return;
      setRevokeError(err instanceof Error ? err.message : "Could not revoke app access.");
    } finally {
      inFlightRevokeRef.current.delete(key);
      if (mountedRef.current) {
        setRevokingKey((current) => (current === key ? null : current));
      }
    }
  };

  const overflowCards = sortedCards.slice(MAX_AUTO_SCAN_THREADS);

  return (
    <section aria-label="Allowed apps" data-cua-allowed-apps="" style={cardStyle}>
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Allowed apps</h2>
          <p style={{ ...text(12, MUTED), margin: 0 }}>
            Apps granted Always allow in conversations on this host. Revoking takes effect immediately.
          </p>
        </div>
        {capability === true ? (
          <button
            type="button"
            disabled={loading || revokingKey !== null}
            onClick={() => setReloadNonce((n) => n + 1)}
            style={{ ...secondaryButtonStyle, opacity: loading || revokingKey !== null ? 0.6 : 1, flexShrink: 0 }}
          >
            {loading ? "Refreshing…" : "Refresh"}
          </button>
        ) : null}
      </div>

      {capability !== true ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {capability === false
            ? "Per-conversation Always-allow app management is not advertised by this host yet."
            : "Checking host support for Always-allow app grants…"}
        </p>
      ) : (
        <>
          {overflowCards.length > 0 ? (
            <label style={{ display: "flex", alignItems: "center", gap: 8, ...text(12, MUTED) }}>
              <span>Inspect older conversation</span>
              <select
                aria-label="Inspect older conversation"
                value={selectedExtraThreadId}
                onChange={(e) => setSelectedExtraThreadId(e.target.value)}
                style={{
                  backgroundColor: "var(--goat2-surface, #FFFFFF)",
                  color: INK,
                  border: "1px solid var(--goat2-border-strong, #DADADA)",
                  borderRadius: 6,
                  padding: "4px 8px",
                  maxWidth: 260,
                  ...text(12, INK),
                }}
              >
                <option value="">Recent {MAX_AUTO_SCAN_THREADS} conversations</option>
                {overflowCards.map((card) => (
                  <option key={card.id} value={card.id}>
                    {threadLabel(card)}
                  </option>
                ))}
              </select>
            </label>
          ) : null}

          {loadError ? (
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
              <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                {loadError}
              </p>
              <button
                type="button"
                disabled={loading || revokingKey !== null}
                onClick={() => setReloadNonce((n) => n + 1)}
                style={{ ...secondaryButtonStyle, opacity: loading || revokingKey !== null ? 0.6 : 1 }}
              >
                Retry
              </button>
            </div>
          ) : null}

          {loading && entries.length === 0 ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>Checking approved apps across recent conversations…</p>
          ) : entries.length === 0 && !loadError ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              No apps always allowed in recent conversations. Apps you grant Always allow on an approval card appear here so you can revoke them at any time.
            </p>
          ) : entries.length > 0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              {entries.map((entry) => {
                const liveCard = cards[entry.threadId];
                const displayTitle = liveCard ? threadLabel(liveCard) : entry.title;
                return (
                <div
                  key={entry.threadId}
                  style={{
                    borderTop: `1px solid ${LINE}`,
                    paddingTop: 10,
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ ...text(12, FAINT, 600), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {displayTitle}
                    </span>
                    {onOpenThread ? (
                      <button
                        type="button"
                        onClick={() => onOpenThread(entry.threadId)}
                        style={{
                          all: "unset",
                          cursor: "pointer",
                          ...text(12, "var(--goat2-accent-blue, #0169CC)", 500),
                          flexShrink: 0,
                        }}
                      >
                        Open conversation
                      </button>
                    ) : null}
                  </div>
                  <ul
                    aria-label={`Approved apps for ${displayTitle}`}
                    style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 6 }}
                  >
                    {entry.apps.map(({ app }) => {
                      const key = `${entry.threadId}\0${app}`;
                      const isRevokingThis = revokingKey === key;
                      const isBusy = loading || revokingKey !== null;
                      return (
                        <li
                          key={app}
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 12,
                            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                            border: "1px solid var(--goat2-border, #ECECEC)",
                            borderRadius: 8,
                            padding: "7px 10px",
                          }}
                        >
                          <span style={{ ...text(13, INK, 500), minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {app}
                          </span>
                          <button
                            type="button"
                            aria-label={`Revoke ${app} for ${displayTitle}`}
                            disabled={isBusy}
                            onClick={() => void handleRevoke(entry.threadId, app)}
                            style={{ ...dangerButtonStyle, opacity: isBusy ? 0.6 : 1, flexShrink: 0 }}
                          >
                            {isRevokingThis ? "Revoking…" : "Revoke"}
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </div>
                );
              })}
            </div>
          ) : null}

          {revokeError ? (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {revokeError}
            </p>
          ) : null}
        </>
      )}
    </section>
  );
}
