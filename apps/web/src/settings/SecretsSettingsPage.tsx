import { useContext, useEffect, useState, type CSSProperties } from "react";
import type { SecretMetadataPatch } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "./projects/styles.tsx";
import { getSecretsCopy } from "./secrets/copy.ts";
import { createHostSecretsStore } from "./secrets/hostAdapter.ts";
import { OnePasswordAccounts } from "./secrets/OnePasswordAccounts.tsx";
import { SecretsLoadFailure, SecretsLoadingSkeleton, type LoadState } from "./secrets/SecretsPageStates.tsx";
import { SecretsVault } from "./secrets/SecretsVault.tsx";
import { SecretCreatePanel } from "./secrets/SecretCreatePanel.tsx";
import { VaultFenceCard } from "./secrets/VaultFenceCard.tsx";
import { SETTINGS_SECRETS_PATH } from "./SettingsMode.tsx";
import { PasskeysStatusRow } from "./PasskeysStatusRow.tsx";
import { ForgetSecretValueOnFailure } from "./secrets/forgetOnFailure.ts";
import "./secrets/secrets.css";
import {
  MASKED_SECRET_DISPLAY,
  SECRET_SCOPES,
  validateSecretName,
  type CreateSecretInput,
  type RotateSecretInput,
  type SecretEntry,
  type SecretScope,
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

export interface SecretsSettingsMainProps {
  readonly store?: SecretsStorePort;
  /** The machine whose vault this is, when it is another one. */
  readonly machineId?: string | undefined;
}

export function SecretsSettingsMain({ store, machineId }: SecretsSettingsMainProps = {}) {
  // Another machine's vault: this computer's OS passkeys are not part of it.
  const remoteVault = useContext(ForgetSecretValueOnFailure);
  const locale = useWebLocale();
  const webT = useWebT();
  const copy = getSecretsCopy(locale);
  const hostClient = useOptionalHostClient();

  const [loadState, setLoadState] = useState<LoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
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

  const handleUpdateSecret = async (id: string, patch: SecretMetadataPatch): Promise<SecretsMutationResult<SecretEntry>> => {
    const result = await activeStore.updateSecret(id, patch);
    if (!result.ok) return result;
    const { entry } = result;
    if (entry) {
      setLoadState((prev) => (prev.kind === "ready" ? { kind: "ready", secrets: prev.secrets.map((item) => (item.id === id ? entry : item)) } : prev));
      setStatusNotice(webT("settings.secrets.statusUpdated", { name: entry.name }));
    } else {
      setReloadNonce((n) => n + 1);
    }
    return result;
  };

  const openCreate = () => {
    setStatusNotice(null);
    setCreateOpen(true);
  };
  const canAdd = loadState.kind === "ready";

  return (
    <main data-secrets-settings="" aria-label={copy.pageTitle} style={PAGE_SHELL}>
      <div style={WIDE_PAGE_COLUMN}>
        <header
          id="vault-overview"
          tabIndex={-1}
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
              onClick={openCreate}
              style={PRIMARY_BUTTON}
              data-secret-btn="primary"
            >
              {copy.addSecretButton}
            </button>
          ) : null}
        </header>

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
            machineId={machineId}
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
          <SecretsLoadFailure state={loadState} copy={copy} onRetry={() => setReloadNonce((n) => n + 1)} />
        ) : (
          <SecretsVault
            secrets={loadState.secrets}
            copy={copy}
            locale={locale}
            onAdd={openCreate}
            onRotate={handleRotateSecret}
            onRevoke={handleRevokeSecret}
            onUpdate={remoteVault ? undefined : handleUpdateSecret}
          />
        )}

        <section
          aria-label={copy.safetyTitle}
          style={{
            ...CARD_STYLE,
            gap: 10,
            padding: "14px 18px",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(13, INK, 600)}>{copy.safetyTitle}</span>
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{remoteVault ? null : webT("settings.secrets.safetyEncrypted") + " "}{copy.safetyBody}</p>
            {remoteVault ? <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.secrets.remoteEditNote")}</p> : null}
          </div>
          {/* Agents reach a saved value only through secret.fetch, which the host sends itself. */}
          <div
            data-secrets-agent-access="through-goat"
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "flex-start",
              gap: 6,
              borderTop: "1px solid var(--border-subtle, var(--goat2-line, #F0F0F0))",
              paddingTop: 10,
            }}
          >
            <StatusPill dot tone="muted" label={copy.agentAccessTitle} />
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.agentAccessBody}</p>
          </div>
        </section>

        {remoteVault ? null : <VaultFenceCard />}
        {remoteVault ? null : <PasskeysStatusRow />}
        <OnePasswordAccounts />
      </div>
    </main>
  );
}

export const SecretsSettingsPage = SecretsSettingsMain;
