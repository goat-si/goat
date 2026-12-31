// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/SecretRequestCard.tsx @916b5cc.
// A secret, login, one-time code or payment card request. The header holds what GOAT checked, the note below it holds what the
// agent wrote. A value goes from the masked input to the host (answer_secret_request) and is cleared once it was accepted.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import {
  type EnvironmentId,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2TurnItem,
} from "@goat2/contracts";
import type { MachineRef, SecretRequestAnswer } from "@goat2/contracts-rs";
import { sanitizeAccessibleSecretLabel, threadKeyParts } from "@goat2/client";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  vaultChoiceAnswer,
  type SecretRequestExtras,
  type SecretVaultChoice,
  type VaultSkipReason,
} from "@goat2/client/secret-request-extras";
import {
  agentTextLine,
  canonicalSecretOrigin,
  canSaveSecretToVault,
  secretAgentAccess,
  secretReceipt,
  suggestedVaultChoice,
  type SecretReceipt as SecretReceiptState,
} from "@goat2/client/secret-request-presentation";
import type { SecretRequestDraft } from "@goat2/client/secret-request-drafts";
import { isValidPendingKeyName } from "@goat2/client/secret-names";
import { openUrlInPreview } from "../../browser/openFileInPreview.ts";
import { openEnvironmentUrlExternally } from "../../browser/openEnvironmentUrl.ts";
import { usePanelThreadRef } from "../../rightPanel/panelThreadContext.ts";
import { usePreviewAvailable } from "../../browser/previewRuntime.ts";
import {
  secretRequestDraftKey,
  secretRequestDrafts,
  useSecretRequestDraft,
} from "../../dock/secretRequestDraftStore.ts";
import { useSecretRequestActions, type SecretRequestTarget, type SecretSendError } from "../../dock/useSecretRequestActions.ts";
import { useLocalMachineName } from "../../fleet/fleetSnapshot.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { PROTECTED_HOSTS } from "../../lib/protectedHosts.ts";
import { useProtectedSecret } from "../../lib/useProtectedSecret.ts";
import { cn } from "../../lib/utils";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { LockIcon } from "../solar";
import { QUIET_CARD_BUTTON } from "../../dock/requestCardStyles.ts";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Switch } from "../ui/switch";
import { toastManager } from "../ui/toast";
import { OnePasswordReferenceHelp } from "../../secrets/OnePasswordReferenceHelp.tsx";
import { readReference, useOnePassword } from "../../secrets/onePasswordStore.ts";
import { RemoteVaultLocationBanner } from "../../secrets/RemoteVaultLocationBanner.tsx";
import { SecretBrowserPreviewFrame } from "../../secrets/SecretBrowserPreviewFrame.tsx";
import { SecretReceipt, secretReceiptText } from "../../secrets/SecretReceipt.tsx";
import { EMPTY_CARD, SecretCardFields, SecretLoginFields, SecretValueField } from "../../secrets/SecretRequestFields.tsx";
import { secretAnswer } from "../../secrets/secretAnswer.ts";
import { SecretSystemHeader } from "../../secrets/SecretSystemHeader.tsx";
import { SecretVaultChoices } from "../../secrets/SecretVaultChoices.tsx";

export type SecretRequestTurnItem = Extract<OrchestrationV2TurnItem, { type: "secret_request" }>;

/** What the host sent beside the turn item. The timeline keeps none of it, so everything here is optional. */
export interface SecretRequestHostFacts {
  readonly kind: string;
  readonly extras: SecretRequestExtras;
  readonly originConflict: boolean;
  readonly machine?: MachineRef | undefined;
}

export interface SecretRequestCardProps {
  readonly environmentId: EnvironmentId;
  readonly item: SecretRequestTurnItem;
  readonly hostFacts?: SecretRequestHostFacts | undefined;
  readonly visibility?: OrchestrationV2ProjectedTurnItem["visibility"];
  readonly layout?: "dock";
  readonly disabled?: boolean;
  readonly onSubmit?: (answer: SecretRequestAnswer) => Promise<void> | void;
  readonly onDecline?: () => Promise<void> | void;
}

const SKIP_KEYS: Readonly<Record<VaultSkipReason, WebTranslationKey>> = {
  idp_blocked: "secret.skip.idpBlocked",
  origin_mismatch: "secret.skip.originMismatch",
  insecure_origin: "secret.skip.insecureOrigin",
  account_choice: "secret.skip.accountChoice",
  vault_locked: "secret.skip.vaultLocked",
  other_machine: "secret.skip.otherMachine",
  sandbox_bypass: "secret.skip.sandboxBypass",
  no_secret: "secret.skip.noSecret",
  field_kind: "secret.skip.fieldKind",
  agent_script: "secret.skip.agentScript",
};

/** `busy` and `route_changed` have no line of their own: the button or the header already says it. */
const ERROR_KEYS: Readonly<Partial<Record<SecretSendError, WebTranslationKey>>> = {
  route_locked: "secret.error.routeLocked",
  name_taken: "secret.error.nameTaken",
  save_failed: "secret.error.save",
  vault_locked: "secret.skip.vaultLocked",
  decline_failed: "secret.error.decline",
  answer_failed: "secret.error.submit",
  answer_failed_after_save: "secret.error.savedNotSent",
  route_changed_after_save: "secret.error.savedNotSent",
};

const KIND_KEYS: Readonly<Record<"login" | "card" | "code" | "secret", WebTranslationKey>> = {
  login: "secret.badge.login",
  card: "secret.badge.card",
  code: "secret.badge.code",
  secret: "secret.badge.secret",
};

type CardKind = keyof typeof KIND_KEYS;

function suggestVaultName(label: string): string {
  const name = Array.from(label.trim().toUpperCase(), (char) => (isValidPendingKeyName(char) ? char : "_"))
    .join("")
    .slice(0, 64);
  return isValidPendingKeyName(name) ? name : "SECRET";
}

function emptyInputs(form: HTMLFormElement | null): void {
  for (const input of form?.querySelectorAll("input") ?? []) input.value = "";
}

/** Without a parent that answers, the card talks to the host itself (the timeline). */
async function answerThroughHost(
  client: ReturnType<typeof useOptionalHostClient>,
  target: SecretRequestTarget,
  answer: SecretRequestAnswer,
): Promise<void> {
  if (!client) throw new Error("no host");
  const body = {
    threadId: target.threadId,
    requestId: target.requestId,
    answer,
    ...(target.machine ? { machine: target.machine } : {}),
  };
  const result =
    typeof client.answerSecretRequest === "function"
      ? await client.answerSecretRequest(body)
      : await client.command({ type: "answer_secret_request", ...body });
  if (!result.ok) throw new Error("not accepted");
}

export function SecretRequestCard(props: SecretRequestCardProps) {
  return <SecretRequestCardContent key={props.environmentId + ":" + props.item.id} {...props} />;
}

function SecretRequestCardContent({
  environmentId,
  item,
  hostFacts,
  visibility = "local",
  layout,
  disabled = false,
  onSubmit,
  onDecline,
}: SecretRequestCardProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const localMachineName = useLocalMachineName();
  const previewAvailable = usePreviewAvailable(environmentId);
  // With the machine's name at that moment, because an answered card no longer asks the host about its route.
  const [sent, setSent] = useState<{ readonly receipt: SecretReceiptState; readonly machine: string } | null>(null);
  const threadId = threadKeyParts(item.threadId)?.threadId ?? item.threadId;
  const draftKey = secretRequestDraftKey(threadId, item.id);
  const setDraftField = (field: keyof SecretRequestDraft, value: string) => {
    secretRequestDrafts.write(draftKey, { ...secretRequestDrafts.read(draftKey), [field]: value });
  };
  const [cardValues, setCardValues] = useState(EMPTY_CARD);
  const [savedCardId, setSavedCardId] = useState<string | null>(null);
  const [saveOn, setSaveOn] = useState(false);
  const [vaultName, setVaultName] = useState(() => suggestVaultName(item.label));
  const [takenOver, setTakenOver] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<SecretSendError | null>(null);

  const kind: CardKind =
    item.requestKind ?? (hostFacts?.kind === "code" ? "code" : "secret");
  const settled: SecretReceiptState | null =
    sent?.receipt ??
    (item.secretStatus === "pending"
      ? null
      : secretReceipt({
          outcome: item.secretStatus === "saved" ? "answered" : item.secretStatus,
          delivery: item.delivery,
          origin: canonicalSecretOrigin(item.siteOrigin) ?? undefined,
        }));
  const open = settled === null && visibility === "local";

  const actions = useSecretRequestActions({
    client,
    threadId: item.threadId,
    requestId: item.id,
    machine: hostFacts?.machine,
    siteOrigin: item.siteOrigin,
    originConflict: hostFacts?.originConflict === true,
    delivery: item.delivery,
    active: open && !disabled,
    answer: async (answer, target) => {
      if (answer.type === "decline" && onDecline) await onDecline();
      else if (onSubmit) await onSubmit(answer);
      else await answerThroughHost(client, target, answer);
    },
  });

  // The machine that asked reads the reference, so its accounts count.
  const onePassword = useOnePassword(client, {
    machine: hostFacts?.machine,
    active: open && !disabled && (kind === "secret" || kind === "code"),
  });
  const [accountId, setAccountId] = useState<string | null>(null);
  const account = onePassword.accounts.find((item) => item.id === accountId) ?? onePassword.accounts[0];

  const formId = useId();
  const draft = useSecretRequestDraft({
    threadId,
    requestId: item.id,
    formId,
    pending: settled === null,
    takesPastedKey: open && !disabled && !actions.inputLocked && (kind === "secret" || kind === "code"),
  });
  const protectedSecret = useProtectedSecret({ active: open && !disabled });
  const imeForm = useImeSafeFormProps({
    onBlur(event) {
      if (protectedSecret.revealed && !event.currentTarget.contains(event.relatedTarget as Node | null)) {
        protectedSecret.mask();
      }
    },
  });
  const formRef = useRef<HTMLFormElement | null>(null);
  const secretId = useId();
  const usernameId = useId();
  const setupKeyId = useId();
  const saveNameId = useId();
  const privacyId = useId();
  const errorId = useId();
  const panelRef = usePanelThreadRef(scopeThreadRef(environmentId, item.threadId));

  // ratchet-allow react-effect-hooks -- Clears sensitive DOM input values on unmount so credentials never linger in detached nodes.
  useEffect(() => {
    const form = formRef.current;
    return () => emptyInputs(form);
  }, []);

  // From the page's own connection. The name in the host's reply is never shown: a host could give another machine's.
  const knownMachine = actions.machine?.name.trim() || actions.connectedHost || localMachineName?.trim() || null;
  const machineName = knownMachine ?? t("secret.route.thisDevice");
  const machineInText = knownMachine ?? t("secret.route.thisDeviceInline");
  const label = agentTextLine(item.label);
  const safeLabel = sanitizeAccessibleSecretLabel(label, t("secret.badge.secret"), draft.secret);
  const example = item.placeholder ? agentTextLine(item.placeholder, 80) : "";

  if (settled !== null) {
    return (
      <SecretReceipt
        receipt={settled}
        label={safeLabel}
        machineName={sent?.machine ?? machineInText}
        status={item.secretStatus !== "pending" ? item.secretStatus : settled.type === "skipped" ? "declined" : "saved"}
      />
    );
  }

  if (visibility !== "local") {
    return (
      <section
        aria-label={t(KIND_KEYS[kind])}
        data-secret-request-card=""
        data-secret-request-status="pending-elsewhere"
        data-v2-item-type="secret_request"
        className="flex min-w-0 items-center gap-2 rounded-(--radius-control) border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3 py-2 text-xs text-muted-foreground"
      >
        <LockIcon aria-hidden="true" className="size-3.5 shrink-0" />
        <bdi className="min-w-0 truncate font-medium text-foreground/90">{label}</bdi>
        <span aria-hidden="true">·</span>
        <span>{t("secret.pendingElsewhere")}</span>
      </section>
    );
  }

  const extras = hostFacts?.extras;
  // The host sends saved items with its connection report. The request itself is only read when the report has none.
  const reported = actions.vaultItems;
  const items = reported && (reported.vaultSkip !== null || reported.vaultChoices.length > 0) ? reported : extras;
  const vaultSkip = items?.vaultSkip ?? null;
  const choices = items?.vaultChoices ?? [];
  const savedCard = kind === "card" ? choices.find((choice) => choice.id === savedCardId) : undefined;
  // The host no longer offers the picked card. Its security code must not go out with another one.
  if (savedCardId !== null && !savedCard) {
    setSavedCardId(null);
    setCardValues(EMPTY_CARD);
  }
  const origin = actions.originConflict ? null : canonicalSecretOrigin(item.siteOrigin);
  const canInteract = !disabled && !submitting && Boolean(onSubmit || onDecline || client);
  const canEnter = canInteract && !actions.inputLocked;
  const reference = kind === "secret" || kind === "code" ? readReference(draft.secret, account) : null;
  const isReference = reference !== null;
  // The timeline does not know the exact kind, so only a request with the host's own facts offers to save.
  const offersSave =
    hostFacts !== undefined &&
    canSaveSecretToVault(kind, actions.canSaveItems) &&
    actions.canSave &&
    !isReference &&
    !savedCard &&
    vaultSkip !== "sandbox_bypass";
  const saves = offersSave && saveOn;
  const suggested = suggestedVaultChoice({
    origin: item.siteOrigin,
    choices, vaultSkip,
    inputLocked: actions.inputLocked,
    protectedHosts: PROTECTED_HOSTS,
  });

  const answerNow = secretAnswer({
    kind, draft, reference,
    card: cardValues,
    savedCardId: savedCard?.id,
    referenceProvider: account?.id ?? "1password",
  });

  const send = async (answer: SecretRequestAnswer, vaultItemName?: string) => {
    setSubmitting(true);
    setError(null);
    const result = await actions.send(answer, {
      ...(saves
        ? { save: { name: vaultName.trim(), description: t("secret.vault.savedDescription") } }
        : {}),
      ...(vaultItemName ? { vaultItemName } : {}),
    });
    setSubmitting(false);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    secretRequestDrafts.clear(draftKey);
    protectedSecret.mask();
    setCardValues(EMPTY_CARD);
    setSent({ receipt: result.receipt, machine: machineInText });
    // The dock removes the card as soon as the host accepts the answer, so its receipt is shown as a notice.
    if (layout === "dock" && answer.type !== "decline") {
      toastManager.add({
        // A notice speaks for GOAT, so the agent's label stays out of it.
        title: t("secret.receipt.title"),
        description: secretReceiptText(t, result.receipt, { label: safeLabel, machine: machineInText }),
      });
    }
  };

  const useChoice = (choice: SecretVaultChoice) => {
    if (kind !== "card") return void send(vaultChoiceAnswer(choice), choice.name);
    // A card still needs its security code. What was typed belongs to another card, also in the fields that go away now.
    emptyInputs(formRef.current);
    setCardValues(EMPTY_CARD);
    setSavedCardId(choice.id === savedCard?.id ? null : choice.id);
    if (choice.id !== savedCard?.id) formRef.current?.querySelector<HTMLInputElement>('[autocomplete="cc-csc"]')?.focus();
  };

  const handleFormSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (answerNow && canEnter && saveNameValid) void send(answerNow, savedCard?.name);
  };

  const takeOver = async () => {
    if (origin === null) return;
    const opened = await openUrlInPreview({ threadRef: panelRef, url: origin });
    if (opened._tag === "Failure") {
      try {
        await openEnvironmentUrlExternally(environmentId, origin);
      } catch {
        toastManager.add({ type: "error", title: t("pullRequestPanel.openLinkFailedTitle") });
        return;
      }
    }
    setTakenOver(true);
  };

  const saveNameValid = !saves || isValidPendingKeyName(vaultName.trim());
  const canSubmit = canEnter && !actions.settling && saveNameValid && answerNow !== null;
  const errorKey = error === null ? undefined : ERROR_KEYS[error];
  const ids = {
    secret: secretId,
    username: usernameId,
    setupKey: setupKeyId,
    describedBy: errorKey ? privacyId + " " + errorId : privacyId,
  };
  const field = {
    ids,
    protectedSecret,
    disabled: !canEnter,
    submitting,
    invalid: errorKey !== undefined,
  };
  const privacyText =
    item.delivery === "file"
      ? t("secret.privacy.file")
      : origin !== null
        ? t("secret.privacy.siteOrigin", { origin })
        : t("secret.privacy.default");
  const singleValue = kind === "secret" || kind === "code";

  return (
    <form
      ref={formRef}
      id={formId}
      aria-label={t(KIND_KEYS[kind])}
      data-secret-request-card=""
      data-secret-request-status="pending"
      data-protected-secret={protectedSecret.phase}
      data-v2-item-type="secret_request"
      {...imeForm}
      onSubmit={handleFormSubmit}
      className={cn(
        "min-w-0 space-y-3 text-foreground",
        layout === "dock"
          ? "w-full px-3 py-2.5"
          : "rounded-(--radius-card) border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3.5 py-3",
      )}
    >
      <SecretSystemHeader
        actions={actions}
        machineName={machineName}
        origin={origin}
        access={secretAgentAccess(item.delivery)}
      />

      <div data-secret-agent-note="" className="min-w-0 space-y-0.5">
        <p className="text-xs text-muted-foreground">
          {t("secret.agentNote.title")} · {t(KIND_KEYS[kind])}
        </p>
        {singleValue ? (
          <label htmlFor={secretId} className="block break-words text-sm font-semibold text-foreground">
            <bdi>{label}</bdi>
          </label>
        ) : (
          <h3 className="break-words text-sm font-semibold text-foreground">
            <bdi>{label}</bdi>
          </h3>
        )}
        {item.reason.trim() ? (
          <p className="break-words text-xs leading-relaxed text-muted-foreground">
            <bdi>{agentTextLine(item.reason, 600)}</bdi>
          </p>
        ) : null}
        {example ? (
          <p className="break-words text-xs text-muted-foreground">
            <bdi>{example}</bdi>
          </p>
        ) : null}
      </div>

      {extras?.previewImageDataUrl && origin !== null ? (
        <SecretBrowserPreviewFrame origin={origin} imageDataUrl={extras.previewImageDataUrl} />
      ) : null}

      <RemoteVaultLocationBanner {...{ client, kind, delivery: item.delivery, siteOrigin: origin, disabled: !canInteract }}
        threadId={item.threadId} requestId={item.id} machine={actions.machine} machineName={machineInText} />

      <SecretVaultChoices
        choices={choices}
        suggestedId={suggested?.id ?? null}
        pickedId={kind === "card" ? (savedCard?.id ?? null) : undefined}
        disabled={!canEnter}
        onUse={useChoice}
      />

      {kind === "card" ? (
        <SecretCardFields
          idPrefix={secretId}
          values={cardValues}
          savedCardName={savedCard?.name}
          revealed={protectedSecret.revealed}
          disabled={!canEnter}
          onField={(key, value) => setCardValues((prev) => ({ ...prev, [key]: value }))}
        />
      ) : kind === "login" ? (
        <SecretLoginFields {...field} draft={draft} onField={setDraftField} />
      ) : (
        <SecretValueField
          {...field}
          value={draft.secret}
          autoComplete={kind === "code" ? "one-time-code" : "current-password"}
          placeholder={t("secret.field.placeholder")}
          onChange={(value) => setDraftField("secret", value)}
        />
      )}

      <OnePasswordReferenceHelp
        accounts={onePassword.accounts}
        account={account}
        value={draft.secret}
        disabled={!canEnter}
        onAccount={setAccountId}
        onValue={(value) => setDraftField("secret", value)}
      />

      {vaultSkip !== null && !savedCard ? (
        <p data-secret-vault-skip={vaultSkip} className="text-xs text-muted-foreground">
          {t(SKIP_KEYS[vaultSkip], { machine: machineInText })}
        </p>
      ) : null}

      {isReference ? <p className="text-xs text-muted-foreground">{t("composer.addSecretReferenceNote")}</p> : null}

      {offersSave ? (
        <div className="flex min-w-0 flex-col gap-1.5">
          <div className="flex min-w-0 items-center justify-between gap-2 text-xs">
            <span>
              {actions.machine ? t("secret.vault.saveRemote", { machine: machineName }) : t("secret.vault.saveLocal")}
            </span>
            <Switch
              size="sm"
              data-secret-save-toggle=""
              aria-label={
                actions.machine ? t("secret.vault.saveRemote", { machine: machineName }) : t("secret.vault.saveLocal")
              }
              checked={saveOn}
              disabled={!canEnter}
              onCheckedChange={setSaveOn}
            />
          </div>
          {saves ? (
            <div>
              <label htmlFor={saveNameId} className="mb-1 block text-xs text-muted-foreground">
                {t("secret.vault.name")}
              </label>
              <Input
                id={saveNameId}
                value={vaultName}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                disabled={!canEnter}
                aria-invalid={!saveNameValid || error === "name_taken" || undefined}
                onChange={(event) => setVaultName(event.currentTarget.value)}
              />
              {kind === "card" ? <p className="mt-1 text-xs text-muted-foreground">{t("secret.vault.codeNotSaved")}</p> : null}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">{t("secret.vault.onceNote")}</p>
          )}
        </div>
      ) : null}

      {errorKey ? (
        <p id={errorId} role="alert" className="text-xs text-destructive">
          {t(errorKey, { name: vaultName.trim() })}
        </p>
      ) : null}

      {takenOver ? (
        <p role="status" data-secret-taken-over="" className="text-xs text-foreground">
          {t("secret.takeOver.note")}
        </p>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <p id={privacyId} className="min-w-0 text-xs text-muted-foreground">
            {privacyText}
          </p>
          {protectedSecret.revealed ? (
            <span
              data-protected-auto-hide=""
              className="rounded-md bg-(--surface-row-hover) px-1.5 py-0.5 text-xs tabular-nums text-muted-foreground"
            >
              {t("secret.status.autoHide", { seconds: protectedSecret.remainingAutoHideSeconds })}
            </span>
          ) : null}
        </div>
        <div className="ms-auto flex shrink-0 flex-wrap items-center justify-end gap-1.5">
          {kind === "card" ? (
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              aria-label={
                protectedSecret.revealed ? t("secret.action.hideFieldsAria") : t("secret.action.showFieldsAria")
              }
              aria-pressed={protectedSecret.revealed}
              data-protected-arming={!protectedSecret.revealed && !protectedSecret.armed ? "true" : undefined}
              disabled={submitting || (!protectedSecret.revealed && !protectedSecret.armed)}
              onClick={protectedSecret.toggleReveal}
            >
              {protectedSecret.revealed ? t("secret.action.hide") : t("secret.action.show")}
            </Button>
          ) : null}
          <Button
            type="button"
            size="xs"
            variant="secondary"
            className={QUIET_CARD_BUTTON}
            disabled={!canInteract}
            onClick={() => void send({ type: "decline" })}
          >
            {t("secret.action.decline")}
          </Button>
          {origin !== null && previewAvailable ? (
            <Button
              type="button"
              size="xs"
              variant="secondary"
              className={QUIET_CARD_BUTTON}
              data-secret-take-over={takenOver ? "active" : "idle"}
              disabled={!canInteract}
              onClick={() => (takenOver ? setTakenOver(false) : void takeOver())}
            >
              {takenOver ? t("secret.takeOver.handBack") : t("secret.takeOver.start")}
            </Button>
          ) : null}
          <Button type="submit" size="xs" disabled={!canSubmit}>
            {submitting ? t("secret.action.submitting") : t(saves ? "secret.action.saveAndSend" : "secret.action.send")}
          </Button>
        </div>
      </div>
    </form>
  );
}
