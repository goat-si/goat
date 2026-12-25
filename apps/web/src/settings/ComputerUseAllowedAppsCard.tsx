import { useLatestRef } from "../lib/useLatest.ts";
// Unified Allowed Apps & Revoke card for Settings > Computer use (C5-47).
// Strictly gated on `host_status.computerUseApps`: sends zero commands when false/null,
// scans all non-archived local conversations with bounded concurrency,
// and revokes per-thread Always-allow grants via `revoke_computer_use_app`.
import { useEffect, useRef, useState } from "react";
import type { ComputerUseApp, MachineRef, ThreadCard, ThreadId } from "@goat2/contracts-rs";
import type { CommandBody } from "../host/wire.ts";
import { readComputerUseApps, revokeComputerUseApp } from "../host/computerUseApps.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { CARD_SURFACE } from "../cardSurface.ts";

const SCAN_BATCH_CONCURRENCY = 8;

interface ThreadAppsEntry {
  readonly threadId: ThreadId;
  readonly openKey: string;
  readonly title: string;
  readonly apps: ReadonlyArray<ComputerUseApp>;
}

const cardStyle = {
  ...CARD_SURFACE,
  padding: "16px 18px",
  display: "flex",
  flexDirection: "column",
  gap: 12,
} as const;

const secondaryButtonStyle = {
  background: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "4px 10px",
  ...text(12, INK, 500),
} as const;

const dangerButtonStyle = {
  background: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: "var(--radius-mark)",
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
  isAllEnvironments = false,
  localLabel,
  machine = null,
}: {
  readonly onOpenThread?: (threadId: ThreadId) => void;
  readonly isAllEnvironments?: boolean;
  readonly localLabel?: string;
  /** Another machine whose threads' always-allowed apps this card lists and revokes (that machine runs both;
   * host_status remoteComputerUse). Null or absent: this machine's threads. */
  readonly machine?: MachineRef | null;
}) {
  const t = useWebT();
  const client = useClient();
  const cards = useHostSelector((s) => s.state.cards);
  const [capability, setCapability] = useState<boolean | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [entries, setEntries] = useState<ReadonlyArray<ThreadAppsEntry>>([]);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [revokingKey, setRevokingKey] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const loadSeqRef = useRef(0);
  const capabilityRef = useLatestRef(capability);
  const inFlightRevokeRef = useRef(new Set<string>());

  // oxlint-disable-next-line goat/react-effect-budget -- Tracks unmount so late async C5-47 replies never write state after teardown.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external HostClient host_status.computerUseApps capability feed.
  useEffect(() => (machine ? (setCapability(true), undefined) : client.watchComputerUseAppsCapability(setCapability)), [client, machine?.nodeId]);
  // Every list and revoke goes to the threads' own machine.
  const send = (body: CommandBody, id?: string) => {
    const scoped = machine ? ({ ...body, machine } as CommandBody) : body;
    return id === undefined ? client.command(scoped) : client.command(scoped, id);
  };

  const sortedCards = Object.values(cards)
    .filter((card) =>
      card.archivedAt === null && (machine ? card.machine?.nodeId === machine.nodeId : card.machine == null),
    )
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const targetCards = sortedCards;
  const targetKey = targetCards.map((card) => card.id).sort().join("|");

  // oxlint-disable-next-line goat/react-effect-budget -- Loads per-thread Always-allow apps via C5-47 when capability or target thread set changes.
  useEffect(() => {
    const seq = ++loadSeqRef.current;
    if (capability !== true) {
      setLoading(false);
      setLoadError(null);
      setRevokeError(null);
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

    const snapshotTargets = targetCards.map((card) => ({
      id: card.id,
      openKey: card.machine ? threadKey(card.id, card.machine) : card.id,
      title: threadLabel(card),
    }));
    const scanAll = async () => {
      type ScanOutcome =
        | { readonly ok: true; readonly entry: ThreadAppsEntry | null }
        | { readonly ok: false; readonly error: string };
      const results: ScanOutcome[] = new Array(snapshotTargets.length);
      const cursor = { value: 0 };
      const worker = async () => {
        while (cursor.value < snapshotTargets.length && !cancelled) {
          const idx = cursor.value++;
          const target = snapshotTargets[idx];
          if (!target) continue;
          try {
            const result = await readComputerUseApps(true, target.id, (body) => send(body));
            results[idx] =
              result === null || result.apps.length === 0
                ? { ok: true, entry: null }
                : { ok: true, entry: { threadId: target.id, openKey: target.openKey, title: target.title, apps: result.apps } };
          } catch (err: unknown) {
            results[idx] = {
              ok: false,
              error: err instanceof Error ? err.message : webT("settings.computerUse.allowedApps.loadError"),
            };
          }
        }
      };
      const workerCount = Math.min(SCAN_BATCH_CONCURRENCY, snapshotTargets.length);
      await Promise.all(Array.from({ length: workerCount }, () => worker()));
      return results;
    };
    void scanAll().then((results) => {
      if (cancelled || !mountedRef.current || loadSeqRef.current !== seq) return;
      const nextEntries: ThreadAppsEntry[] = [];
      let firstError: string | null = null;
      for (const item of results) {
        if (!item) continue;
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
    await revokeComputerUseApp(true, threadId, app, (body, id) => send(body, id)).then((updated) => {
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
    }).catch((err: unknown) => {
      if (!mountedRef.current || loadSeqRef.current !== startedSeq) return;
      setRevokeError(err instanceof Error ? err.message : webT("settings.computerUse.allowedApps.revokeError"));
    }).finally(() => {
      inFlightRevokeRef.current.delete(key);
      if (mountedRef.current) {
        setRevokingKey((current) => (current === key ? null : current));
      }
    });
  };

  return (
    <section aria-label={t("settings.computerUse.allowedApps.title")} data-cua-allowed-apps="" style={cardStyle}>
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("settings.computerUse.allowedApps.title")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0 }}>
            {t("settings.computerUse.allowedApps.description")}
          </p>
        </div>
        {capability === true ? (
          <button
            type="button"
            disabled={loading || revokingKey !== null}
            onClick={() => setReloadNonce((n) => n + 1)}
            style={{ ...secondaryButtonStyle, opacity: loading || revokingKey !== null ? 0.6 : 1, flexShrink: 0 }}
          >
            {loading ? t("settings.computerUse.allowedApps.refreshing") : t("settings.computerUse.allowedApps.refresh")}
          </button>
        ) : null}
      </div>

      {isAllEnvironments ? (
        <p data-cua-allowed-apps-local-note="" style={{ ...text(12, FAINT), margin: 0 }}>
          {t("settings.computerUse.allowedApps.localScopeNote", {
            machine: localLabel || t("settings.scope.thisMachine"),
          })}
        </p>
      ) : null}

      {capability !== true ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {capability === false
            ? t("settings.computerUse.allowedApps.notAdvertised")
            : t("settings.computerUse.allowedApps.checkingSupport")}
        </p>
      ) : (
        <>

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
                {t("settings.computerUse.allowedApps.retry")}
              </button>
            </div>
          ) : null}

          {loading && entries.length === 0 ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.computerUse.allowedApps.checking")}</p>
          ) : entries.length === 0 && !loadError ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {t("settings.computerUse.allowedApps.empty")}
            </p>
          ) : entries.length > 0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              {entries.map((entry) => {
                const liveCard = cards[entry.openKey];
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
                        onClick={() => onOpenThread(entry.openKey)}
                        style={{
                          all: "unset",
                          cursor: "pointer",
                          ...text(12, "var(--fg-link)", 500),
                          flexShrink: 0,
                        }}
                      >
                        {t("settings.computerUse.allowedApps.openConversation")}
                      </button>
                    ) : null}
                  </div>
                  <ul
                    aria-label={t("settings.computerUse.allowedApps.listAria", { thread: displayTitle })}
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
                            backgroundColor: "var(--surface-code-well)",
                            borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                            padding: "7px 10px",
                          }}
                        >
                          <span style={{ ...text(13, INK, 500), minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {app}
                          </span>
                          <button
                            type="button"
                            aria-label={t("settings.computerUse.allowedApps.revokeAria", { app, thread: displayTitle })}
                            disabled={isBusy}
                            onClick={() => void handleRevoke(entry.threadId, app)}
                            style={{ ...dangerButtonStyle, opacity: isBusy ? 0.6 : 1, flexShrink: 0 }}
                          >
                            {isRevokingThis ? t("settings.computerUse.allowedApps.revoking") : t("settings.computerUse.allowedApps.revoke")}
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
              <HostErrorText message={revokeError} />
            </p>
          ) : null}
        </>
      )}
    </section>
  );
}
