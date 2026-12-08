import { useContext, useEffect, useId, useState, type CSSProperties } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  INPUT_STYLE,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "./projects/styles.tsx";
import { getSecretsCopy } from "./secrets/copy.ts";
import { createHostSecretsStore } from "./secrets/hostAdapter.ts";
import { SecretCreatePanel } from "./secrets/SecretCreatePanel.tsx";
import { SecretRowCard } from "./secrets/SecretRowCard.tsx";
import { SETTINGS_SECRETS_PATH } from "./SettingsMode.tsx";
import { PasskeysStatusRow } from "./PasskeysStatusRow.tsx";
import { ForgetSecretValueOnFailure } from "./secrets/forgetOnFailure.ts";
import "./secrets/secrets.css";
import {
  countSecretsByScope,
  filterSecrets,
  MASKED_SECRET_DISPLAY,
  SECRET_SCOPES,
  validateSecretName,
  type CreateSecretInput,
  type RotateSecretInput,
  type SecretEntry,
  type SecretScope,
  type SecretScopeFilter,
  type SecretsListResult,
  type SecretsMutationResult,
  type SecretSourceKind,
  type SecretsStorePort,
} from "./secrets/types.ts";

export {
  createHostSecretsStore,
  MASKED_SECRET_DISPLAY,
  SECRET_SCOPES,
  SETTINGS_SECRETS_PATH,
  validateSecretName,
  type CreateSecretInput,
  type RotateSecretInput,
  type SecretEntry,
  type SecretScope,
  type SecretScopeFilter,
  type SecretsListResult,
  type SecretsMutationResult,
  type SecretSourceKind,
  type SecretsStorePort,
};

const WIDE_PAGE_COLUMN: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 720,
  padding: "28px 28px 48px",
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

const SUMMARY_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(170px, 1fr))",
  gap: 10,
};

const METRIC_CARD: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 10,
  padding: "12px 14px",
  display: "flex",
  flexDirection: "column",
  gap: 4,
};

const SCOPE_FILTERS: readonly SecretScopeFilter[] = ["all", ...SECRET_SCOPES];

type LoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly secrets: readonly SecretEntry[] }
  | { readonly kind: "disconnected"; readonly message?: string }
  | { readonly kind: "unavailable"; readonly message?: string }
  | { readonly kind: "error"; readonly message?: string };

export interface SecretsSettingsMainProps {
  readonly store?: SecretsStorePort;
}

function SecretsLoadingSkeleton({ label }: { readonly label: string }) {
  return (
    <div role="status" aria-live="polite" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <span style={text(12, MUTED)}>{label}</span>
      {[0, 1, 2].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          style={{
            ...CARD_STYLE,
            gap: 10,
            opacity: 0.65,
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", gap: 12 }}>
            <div
              style={{
                width: "34%",
                height: 16,
                borderRadius: 6,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
            <div
              style={{
                width: 140,
                height: 22,
                borderRadius: 6,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
          </div>
          <div
            style={{
              width: "58%",
              height: 12,
              borderRadius: 6,
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            }}
          />
        </div>
      ))}
    </div>
  );
}

export function SecretsSettingsMain({ store }: SecretsSettingsMainProps = {}) {
  // Another machine's vault: this computer's OS passkeys are not part of it.
  const remoteVault = useContext(ForgetSecretValueOnFailure);
  const locale = useWebLocale();
  const copy = getSecretsCopy(locale);
  const hostClient = useOptionalHostClient();
  const searchId = useId();

  const [loadState, setLoadState] = useState<LoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
  const [scopeFilter, setScopeFilter] = useState<SecretScopeFilter>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [createOpen, setCreateOpen] = useState(false);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);

  const activeStore = store ?? createHostSecretsStore(hostClient);

  // oxlint-disable-next-line goat/react-effect-budget -- loads the secrets metadata list from the injected or host store on mount and retry
  useEffect(() => {
    let active = true;
    const resolvedStore = store ?? createHostSecretsStore(hostClient);
    setLoadState({ kind: "loading" });
    void resolvedStore
      .listSecrets()
      .then((result) => {
        if (!active) return;
        if (result.ok) {
          setLoadState({ kind: "ready", secrets: result.secrets });
        } else {
          setLoadState({
            kind: result.kind,
            ...(result.message ? { message: result.message } : {}),
          });
        }
      })
      .catch((error: unknown) => {
        if (!active) return;
        const message = error instanceof Error ? error.message : undefined;
        setLoadState({ kind: "error", ...(message ? { message } : {}) });
      });
    return () => {
      active = false;
    };
  }, [store, hostClient, reloadNonce]);

  const handleRetry = () => {
    setReloadNonce((n) => n + 1);
  };

  const handleCreateSecret = async (
    input: CreateSecretInput,
  ): Promise<SecretsMutationResult<SecretEntry>> => {
    const result = await activeStore.createSecret(input);
    if (result.ok) {
      if (result.entry) {
        const created = result.entry;
        setLoadState((prev) =>
          prev.kind === "ready"
            ? { kind: "ready", secrets: [created, ...prev.secrets.filter((s) => s.id !== created.id)] }
            : { kind: "ready", secrets: [created] },
        );
      } else {
        setReloadNonce((n) => n + 1);
      }
      setCreateOpen(false);
      setStatusNotice(copy.statusCreated(input.name));
    }
    return result;
  };

  const handleRotateSecret = async (
    id: string,
    value: string,
  ): Promise<SecretsMutationResult<SecretEntry>> => {
    const result = await activeStore.rotateSecret({ id, value });
    if (result.ok) {
      let rotatedName = id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          kind: "ready",
          secrets: prev.secrets.map((item) => {
            if (item.id !== id) return item;
            rotatedName = result.entry?.name ?? item.name;
            return result.entry ?? { ...item, rotatedAt: new Date().toISOString() };
          }),
        };
      });
      setStatusNotice(copy.statusRotated(rotatedName));
    }
    return result;
  };

  const handleRevokeSecret = async (id: string): Promise<SecretsMutationResult> => {
    const result = await activeStore.revokeSecret(id);
    if (result.ok) {
      let revokedName = id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        const existing = prev.secrets.find((item) => item.id === id);
        if (existing) revokedName = existing.name;
        return {
          kind: "ready",
          secrets: prev.secrets.filter((item) => item.id !== id),
        };
      });
      setStatusNotice(copy.statusRevoked(revokedName));
    }
    return result;
  };

  const secrets = loadState.kind === "ready" ? loadState.secrets : [];
  const counts = countSecretsByScope(secrets);
  const filteredSecrets = filterSecrets(secrets, scopeFilter, searchQuery);
  const vaultCount = secrets.filter((entry) => entry.source === "local_vault").length;
  const refCount = secrets.filter((entry) => entry.source === "secret_reference").length;
  const uniqueDomains = new Set(
    secrets.map((entry) => entry.domain?.trim().toLowerCase()).filter((item): item is string => Boolean(item)),
  ).size;

  const canAdd = loadState.kind === "ready";

  return (
    <main data-secrets-settings="" aria-label={copy.pageTitle} style={PAGE_SHELL}>
      <div style={WIDE_PAGE_COLUMN}>
        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 16,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{copy.pageTitle}</h1>
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.pageSubtitle}</p>
          </div>
          {canAdd ? (
            <button
              type="button"
              onClick={() => {
                setStatusNotice(null);
                setCreateOpen((prev) => !prev);
              }}
              style={createOpen ? SECONDARY_BUTTON : PRIMARY_BUTTON}
              data-secret-btn={createOpen ? "secondary" : "primary"}
            >
              {createOpen ? copy.closeFormButton : copy.addSecretButton}
            </button>
          ) : null}
        </header>

        <section
          aria-label={copy.safetyTitle}
          style={{
            ...SUBTLE_BOX_STYLE,
            padding: "12px 14px",
          }}
        >
          <div style={text(12, INK, 600)}>{copy.safetyTitle}</div>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.safetyBody}</p>
          {/* The host vault is storage only: no agent turn, routine or integration reads a saved value yet. */}
          <div
            data-secrets-agent-access="unavailable"
            style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 4, marginTop: 4 }}
          >
            <StatusPill dot tone="muted" label={copy.agentAccessTitle} />
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.agentAccessBody}</p>
          </div>
        </section>

        {remoteVault ? null : <PasskeysStatusRow />}

        {statusNotice ? (
          <div
            role="status"
            aria-live="polite"
            style={{
              ...SUBTLE_BOX_STYLE,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "8px 12px",
            }}
          >
            <span style={text(12, INK)}>{statusNotice}</span>
            <button
              type="button"
              data-secret-btn="secondary"
              onClick={() => setStatusNotice(null)}
              style={{ ...SECONDARY_BUTTON, padding: "2px 8px" }}
            >
              {copy.closeFormButton}
            </button>
          </div>
        ) : null}

        {createOpen && canAdd ? (
          <SecretCreatePanel
            copy={copy}
            onSubmit={handleCreateSecret}
            onCancel={() => setCreateOpen(false)}
          />
        ) : null}

        {loadState.kind === "loading" ? (
          <SecretsLoadingSkeleton label={copy.loadingLabel} />
        ) : loadState.kind === "disconnected" ||
          loadState.kind === "unavailable" ||
          loadState.kind === "error" ? (
          <section
            role="alert"
            style={{
              ...CARD_STYLE,
              border:
                loadState.kind === "error"
                  ? "1px solid var(--goat2-danger-border, #F2C9C9)"
                  : "1px solid var(--goat2-border, #ECECEC)",
            }}
          >
            <div style={text(14, INK, 600)}>
              {loadState.kind === "disconnected"
                ? copy.disconnectedTitle
                : loadState.kind === "unavailable"
                  ? copy.unavailableTitle
                  : copy.errorTitle}
            </div>
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
              {loadState.message ??
                (loadState.kind === "disconnected"
                  ? copy.disconnectedBody
                  : loadState.kind === "unavailable"
                    ? copy.unavailableBody
                    : copy.errorBody)}
            </p>
            <div>
              <button
                type="button"
                data-secret-btn="secondary"
                onClick={handleRetry}
                style={SECONDARY_BUTTON}
              >
                {copy.retryButton}
              </button>
            </div>
          </section>
        ) : (
          <>
            {secrets.length > 0 ? (
              <section aria-label={copy.summaryTotalLabel} style={SUMMARY_GRID}>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryTotalLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {secrets.length}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryVaultLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {vaultCount}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryReferenceLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {refCount}
                  </span>
                </div>
                <div style={METRIC_CARD}>
                  <span style={text(11, FAINT, 500)}>{copy.summaryDomainsLabel}</span>
                  <span style={{ ...text(18, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                    {uniqueDomains}
                  </span>
                </div>
              </section>
            ) : null}

            {secrets.length > 0 ? (
              <section
                aria-label={copy.scopeFilterLabel}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div
                  role="tablist"
                  aria-label={copy.scopeFilterLabel}
                  style={{ ...SEGMENT_TRACK, flexWrap: "wrap" }}
                >
                  {SCOPE_FILTERS.map((scopeItem) => {
                    const active = scopeFilter === scopeItem;
                    return (
                      <button
                        key={scopeItem}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        onClick={() => setScopeFilter(scopeItem)}
                        style={{
                          ...segmentButtonStyle(active),
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 5,
                          fontVariantNumeric: "tabular-nums",
                        }}
                      >
                        <span>{copy.scopes[scopeItem]}</span>
                        <span style={text(11, active ? MUTED : FAINT)}>{counts[scopeItem]}</span>
                      </button>
                    );
                  })}
                </div>

                <div style={{ flex: "1 1 220px", maxWidth: 320, minWidth: 0 }}>
                  <label htmlFor={searchId} style={{ position: "absolute", width: 1, height: 1, overflow: "hidden", clipPath: "inset(50%)" }}>
                    {copy.searchLabel}
                  </label>
                  <input
                    id={searchId}
                    type="search"
                    value={searchQuery}
                    placeholder={copy.searchPlaceholder}
                    onChange={(event) => setSearchQuery(event.target.value)}
                    style={{ ...INPUT_STYLE, width: "100%" }}
                  />
                </div>
              </section>
            ) : null}

            {secrets.length === 0 ? (
              <section style={{ ...CARD_STYLE, padding: "24px 20px" }}>
                <div style={text(15, INK, 600)}>{copy.emptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.emptyBody}</p>
                {!createOpen ? (
                  <div>
                    <button
                      type="button"
                      onClick={() => setCreateOpen(true)}
                      style={PRIMARY_BUTTON}
                    >
                      {copy.addSecretButton}
                    </button>
                  </div>
                ) : null}
              </section>
            ) : filteredSecrets.length === 0 ? (
              <section style={CARD_STYLE}>
                <div style={text(14, INK, 600)}>{copy.filteredEmptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
                  {copy.filteredEmptyBody}
                </p>
                <div>
                  <button
                    type="button"
                    data-secret-btn="secondary"
                    onClick={() => {
                      setScopeFilter("all");
                      setSearchQuery("");
                    }}
                    style={SECONDARY_BUTTON}
                  >
                    {copy.clearFiltersButton}
                  </button>
                </div>
              </section>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {filteredSecrets.map((entry) => (
                  <SecretRowCard
                    key={entry.id}
                    entry={entry}
                    locale={locale}
                    copy={copy}
                    onRotate={handleRotateSecret}
                    onRevoke={handleRevokeSecret}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </main>
  );
}

export const SecretsSettingsPage = SecretsSettingsMain;
