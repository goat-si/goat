// Calm Recessed Precision strip showing memory-only isolated secret chips above the composer editor.
// Supports 1-click single & batch saving into ManagedSecretsVault, intentional unmask, and dismiss.
// Security invariant: raw secret bytes are never rendered in text or DOM attributes.
import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import {
  CheckIcon,
  CircleAlertIcon,
  EyeIcon,
  LockIcon,
  XIcon,
} from "../components/solar";
import { HintTooltip } from "../HintTooltip.tsx";
import {
  consumeRawIsolatedSecret,
  dismissIsolatedSecret,
  useIsolatedSecretChips,
  vaultAllIsolatedSecrets,
  vaultIsolatedSecret,
  type PlaceholderReplacer,
} from "./composerSecretStore.ts";

const FOCUS_RING = "focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring";

function loadHostSecretsStore(client: HostClient | null): Promise<SecretsStorePort> {
  return import("../settings/secrets/hostAdapter.ts").then(({ createHostSecretsStore }) =>
    createHostSecretsStore(client),
  );
}

export interface ComposerSecretChipStripProps {
  readonly scopeKey: string;
  readonly disabled?: boolean | undefined;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  /** Optional injection point for deterministic unit tests; defaults to host ManagedSecretsVault adapter. */
  readonly secretsStoreOverride?: SecretsStorePort | undefined;
}

export function ComposerSecretChipStrip({
  scopeKey,
  disabled = false,
  onReplacePlaceholder,
  secretsStoreOverride,
}: ComposerSecretChipStripProps) {
  const t = useWebT();
  const hostClient = useOptionalHostClient();
  const chips = useIsolatedSecretChips(scopeKey);
  const [batchVaulting, setBatchVaulting] = useState(false);
  const activeScopeRef = useLatestRef(scopeKey);
  const onReplacePlaceholderRef = useLatestRef(onReplacePlaceholder);

  if (chips.length === 0) return null;

  const pendingChips = chips.filter((chip) => chip.status === "isolated" || chip.status === "error");
  const anyVaulting = batchVaulting || chips.some((chip) => chip.status === "vaulting");
  const resolveStore = (): Promise<SecretsStorePort> =>
    secretsStoreOverride ? Promise.resolve(secretsStoreOverride) : loadHostSecretsStore(hostClient);
  const latestReplacePlaceholder: PlaceholderReplacer = (placeholder, replacement) => {
    onReplacePlaceholderRef.current(placeholder, replacement);
  };

  const handleVaultOne = (chipId: string) => {
    if (disabled) return;
    void resolveStore().then((store) =>
      vaultIsolatedSecret(scopeKey, chipId, store, {
        description: t("composer.secretVaultDescription"),
        onReplacePlaceholder: latestReplacePlaceholder,
        isScopeStillActive: () => activeScopeRef.current === scopeKey,
      }),
    );
  };

  const handleVaultAll = () => {
    if (disabled || batchVaulting || pendingChips.length === 0) return;
    setBatchVaulting(true);
    void resolveStore()
      .then((store) =>
        vaultAllIsolatedSecrets(scopeKey, store, {
          description: t("composer.secretVaultDescription"),
          onReplacePlaceholder: latestReplacePlaceholder,
          isScopeStillActive: () => activeScopeRef.current === scopeKey,
        }),
      )
      .finally(() => {
        setBatchVaulting(false);
      });
  };

  const handleInsertRaw = (chipId: string) => {
    if (disabled) return;
    const consumed = consumeRawIsolatedSecret(scopeKey, chipId);
    if (!consumed) return;
    onReplacePlaceholder(consumed.placeholder, consumed.rawValue);
  };

  const handleDismiss = (chipId: string) => {
    if (disabled) return;
    const dismissed = dismissIsolatedSecret(scopeKey, chipId);
    if (!dismissed) return;
    if (!dismissed.wasVaulted) {
      onReplacePlaceholder(dismissed.placeholder, "");
    }
  };

  return (
    <div
      data-composer-secret-chips="true"
      data-privacy-mask-ignore="true"
      className="mb-2 flex flex-col gap-1.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
          <LockIcon className="size-3.5 shrink-0" aria-hidden="true" />
          <span>
            {pendingChips.length > 0
              ? t(
                  pendingChips.length === 1
                    ? "composer.secretIsolatedNoticeOne"
                    : "composer.secretIsolatedNoticeOther",
                  { count: pendingChips.length },
                )
              : t("composer.secretAllVaultedNotice")}
          </span>
        </span>
        {pendingChips.length >= 2 && !disabled ? (
          <button
            type="button"
            data-secret-batch-vault="true"
            disabled={anyVaulting}
            className={
              "inline-flex items-center gap-1 rounded-md border border-border/80 bg-background px-2 py-0.5 text-xs font-medium text-foreground transition-colors hover:bg-muted/80 disabled:opacity-50 " +
              FOCUS_RING
            }
            onClick={handleVaultAll}
          >
            <LockIcon className="size-3 shrink-0" aria-hidden="true" />
            <span>
              {batchVaulting
                ? t("composer.secretSavingToVault")
                : t("composer.secretSaveAllToVault", { count: pendingChips.length })}
            </span>
          </button>
        ) : null}
      </div>

      <div
        className="flex flex-wrap items-center gap-1.5"
        role="list"
        aria-label={t("composer.secretStripAria")}
      >
        {chips.map((chip) => {
          const isVaulted = chip.status === "vaulted";
          const isVaulting = chip.status === "vaulting";
          const isError = chip.status === "error";
          const categoryLabel = t(chip.categoryKey);
          return (
            <div
              key={chip.id}
              role="listitem"
              data-secret-chip={chip.id}
              data-secret-status={chip.status}
              className="inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-md border border-border/80 bg-muted/60 px-2 py-1 text-xs text-foreground"
            >
              {isVaulted ? (
                <CheckIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
              ) : isError ? (
                <CircleAlertIcon className="size-3.5 shrink-0 text-destructive" aria-hidden="true" />
              ) : (
                <LockIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
              )}

              <span data-secret-masked-preview="true" className="font-mono font-medium">
                {chip.maskedPreview}
              </span>
              <span className="text-muted-foreground">{categoryLabel}</span>

              {isVaulted && chip.vaultRef ? (
                <span
                  data-secret-vault-ref="true"
                  className="rounded border border-border/80 bg-background px-1.5 py-0.5 font-mono text-xs text-muted-foreground"
                >
                  {chip.vaultRef}
                </span>
              ) : null}

              {!isVaulted && !disabled ? (
                <button
                  type="button"
                  data-secret-save-vault={chip.id}
                  disabled={isVaulting || batchVaulting}
                  className={
                    "inline-flex items-center rounded border border-border/80 bg-background px-1.5 py-0.5 text-xs font-medium text-foreground transition-colors hover:bg-muted/80 disabled:opacity-50 " +
                    FOCUS_RING
                  }
                  onClick={() => handleVaultOne(chip.id)}
                >
                  {isVaulting
                    ? t("composer.secretSavingToVault")
                    : t("composer.secretSaveToVault")}
                </button>
              ) : null}

              {!isVaulted && !disabled ? (
                <HintTooltip label={t("composer.secretInsertRawHint")} describe>
                  <button
                    type="button"
                    data-secret-insert-raw={chip.id}
                    disabled={isVaulting || batchVaulting}
                    aria-label={t("composer.secretInsertRawAria", { label: categoryLabel })}
                    className={
                      "inline-flex items-center gap-1 rounded px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-50 " +
                      FOCUS_RING
                    }
                    onClick={() => handleInsertRaw(chip.id)}
                  >
                    <EyeIcon className="size-3 shrink-0" aria-hidden="true" />
                    <span>{t("composer.secretInsertRaw")}</span>
                  </button>
                </HintTooltip>
              ) : null}

              {!disabled ? (
                <HintTooltip label={t("composer.secretDismissHint")} describe>
                  <button
                    type="button"
                    data-secret-dismiss={chip.id}
                    disabled={isVaulting}
                    aria-label={t("composer.secretDismissAria", { label: categoryLabel })}
                    className={
                      "inline-flex size-4 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-50 " +
                      FOCUS_RING
                    }
                    onClick={() => handleDismiss(chip.id)}
                  >
                    <XIcon className="size-3" aria-hidden="true" />
                  </button>
                </HintTooltip>
              ) : null}

              {isError && chip.errorMessage ? (
                <span
                  role="alert"
                  data-secret-error={chip.id}
                  className="basis-full text-xs text-destructive"
                >
                  {chip.errorMessage}
                </span>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}
