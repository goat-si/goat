// Calm strip above the composer editor for keys the person pasted: save to the vault, open details, or remove.
// Security invariant: a value is never rendered here. Only the details popover can show one, for a moment.
import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { fillVisibleSecretCard, useVisibleSecretCard } from "../dock/secretRequestDraftStore.ts";
import type { SecretsStorePort } from "../settings/secrets/types.ts";
import { threadKeyParts } from "@goat2/client";
import { CheckIcon, ChevronDownIcon, CircleAlertIcon, LockIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverTrigger } from "../components/ui/popover";
import { HintTooltip } from "../HintTooltip.tsx";
import { ComposerSecretChipPopover } from "./ComposerSecretChipPopover.tsx";
import {
  dismissIsolatedSecret,
  readIsolatedSecret,
  SECRET_REFERENCE_RULE_ID,
  threadKeyForSecretScope,
  useIsolatedSecretChips,
  vaultAllIsolatedSecrets,
  vaultIsolatedSecret,
  type IsolatedSecretChip,
  type PlaceholderReplacer,
} from "./composerSecretStore.ts";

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
  const threadKey = threadKeyForSecretScope(scopeKey);
  const visibleCard = useVisibleSecretCard(threadKey === null ? null : (threadKeyParts(threadKey)?.threadId ?? threadKey));
  const [batchVaulting, setBatchVaulting] = useState(false);
  const activeScopeRef = useLatestRef(scopeKey);
  const onReplacePlaceholderRef = useLatestRef(onReplacePlaceholder);

  if (chips.length === 0) return null;

  const pendingChips = chips.filter((chip) => chip.status === "isolated" || chip.status === "error");
  const savableCount = pendingChips.filter((chip) => chip.ruleId !== SECRET_REFERENCE_RULE_ID).length;
  const anyVaulting = batchVaulting || chips.some((chip) => chip.status === "vaulting");
  const resolveStore = (): Promise<SecretsStorePort> =>
    secretsStoreOverride ? Promise.resolve(secretsStoreOverride) : loadHostSecretsStore(hostClient);
  const vaultOptions = {
    description: t("composer.secretVaultDescription"),
    nameTakenMessage: (name: string) => t("composer.secretVaultNameTaken", { name }),
    onReplacePlaceholder: (placeholder: string, replacement: string) =>
      onReplacePlaceholderRef.current(placeholder, replacement),
    isScopeStillActive: () => activeScopeRef.current === scopeKey,
  };

  const handleVaultOne = (chipId: string) => {
    if (disabled) return;
    void resolveStore().then((store) => vaultIsolatedSecret(scopeKey, chipId, store, vaultOptions));
  };

  const handleVaultAll = () => {
    if (disabled || batchVaulting || savableCount === 0) return;
    setBatchVaulting(true);
    void resolveStore()
      .then((store) => vaultAllIsolatedSecrets(scopeKey, store, vaultOptions))
      .finally(() => {
        setBatchVaulting(false);
      });
  };

  const handleDismiss = (chipId: string) => {
    if (disabled) return;
    const dismissed = dismissIsolatedSecret(scopeKey, chipId);
    if (dismissed && !dismissed.wasVaulted) onReplacePlaceholder(dismissed.placeholder, "");
  };

  return (
    <div data-composer-secret-chips="true" data-privacy-mask-ignore="true" className="mb-2 flex flex-col gap-1.5">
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
        {savableCount >= 2 && !disabled ? (
          <Button
            type="button"
            size="xs"
            variant="ghost"
            data-secret-batch-vault="true"
            disabled={anyVaulting}
            onClick={handleVaultAll}
          >
            {batchVaulting
              ? t("composer.secretSavingToVault")
              : t("composer.secretSaveAllToVault", { count: savableCount })}
          </Button>
        ) : null}
      </div>

      <div className="flex flex-wrap items-center gap-1.5" role="list" aria-label={t("composer.secretStripAria")}>
        {chips.map((chip) => (
          <SecretChip
            key={chip.id}
            chip={chip}
            olderName={chips.find((other) => other.id === chip.duplicateOfId)?.suggestedName ?? null}
            disabled={disabled}
            busy={batchVaulting}
            onReplacePlaceholder={onReplacePlaceholder}
            onFillCard={
              visibleCard === null
                ? null
                : () => {
                    const value = readIsolatedSecret(chip.id);
                    if (value !== undefined) fillVisibleSecretCard(visibleCard, value);
                  }
            }
            onVault={() => handleVaultOne(chip.id)}
            onDismiss={() => handleDismiss(chip.id)}
          />
        ))}
      </div>
    </div>
  );
}

function SecretChip({
  chip,
  olderName,
  disabled,
  busy,
  onReplacePlaceholder,
  onFillCard,
  onVault,
  onDismiss,
}: {
  readonly chip: IsolatedSecretChip;
  readonly olderName: string | null;
  readonly disabled: boolean;
  readonly busy: boolean;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  readonly onFillCard: (() => void) | null;
  readonly onVault: () => void;
  readonly onDismiss: () => void;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const isVaulted = chip.status === "vaulted";
  const isVaulting = chip.status === "vaulting";
  const isError = chip.status === "error";
  const categoryLabel = t(chip.categoryKey);
  const StatusIcon = isVaulted ? CheckIcon : isError ? CircleAlertIcon : LockIcon;
  const label = (
    <>
      <StatusIcon
        className={isError ? "size-3.5 shrink-0 text-destructive" : "size-3.5 shrink-0 text-muted-foreground"}
        aria-hidden="true"
      />
      <span className="min-w-0 truncate font-medium">{chip.suggestedName}</span>
      <span data-secret-masked-preview="true" className="font-mono text-muted-foreground">
        {chip.maskedPreview}
      </span>
    </>
  );
  return (
    <div
      role="listitem"
      data-secret-chip={chip.id}
      data-secret-status={chip.status}
      className="inline-flex max-w-full flex-wrap items-center gap-1 rounded-md bg-(--surface-code-well) px-1.5 py-0.5 text-xs text-foreground"
    >
      {isVaulted || disabled ? (
        <span className="inline-flex min-w-0 items-center gap-1.5 px-0.5">
          {label}
          {isVaulted && chip.vaultRef ? (
            <span data-secret-vault-ref="true" className="font-mono text-muted-foreground">
              {chip.vaultRef}
            </span>
          ) : null}
        </span>
      ) : (
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger
            data-secret-manage={chip.id}
            disabled={isVaulting || busy}
            aria-label={t("composer.secretManageAria", { name: chip.suggestedName, label: categoryLabel })}
            className="inline-flex min-w-0 cursor-pointer items-center gap-1.5 rounded-sm px-0.5 py-0.5 outline-none hover:bg-accent focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-64"
          >
            {label}
            <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
          </PopoverTrigger>
          {open ? (
            <ComposerSecretChipPopover
              key={chip.suggestedName}
              chip={chip}
              olderName={olderName}
              onReplacePlaceholder={onReplacePlaceholder}
              onFillCard={onFillCard}
              onClose={() => setOpen(false)}
            />
          ) : null}
        </Popover>
      )}

      {!isVaulted && !disabled && chip.ruleId !== SECRET_REFERENCE_RULE_ID ? (
        <Button
          type="button"
          size="micro"
          variant="ghost-muted"
          data-secret-save-vault={chip.id}
          disabled={isVaulting || busy}
          onClick={onVault}
        >
          {isVaulting ? t("composer.secretSavingToVault") : t("composer.secretSaveToVault")}
        </Button>
      ) : null}

      {!disabled ? (
        <HintTooltip label={t("composer.secretDismissHint")} describe>
          <Button
            type="button"
            size="icon-tiny"
            variant="ghost-muted"
            data-secret-dismiss={chip.id}
            disabled={isVaulting}
            aria-label={t("composer.secretDismissAria", { label: chip.suggestedName })}
            onClick={onDismiss}
          >
            <XIcon aria-hidden="true" />
          </Button>
        </HintTooltip>
      ) : null}

      {isError && chip.errorMessage ? (
        <span role="alert" data-secret-error={chip.id} className="basis-full text-xs text-destructive">
          {chip.errorMessage}
        </span>
      ) : null}
    </div>
  );
}
