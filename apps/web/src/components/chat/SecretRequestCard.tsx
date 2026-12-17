import { HostErrorText } from "../../i18n/HostErrorText";
// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/SecretRequestCard.tsx @916b5cc.
// Renders secret, login, OTP, and payment card requests with masked password inputs, show/hide toggles,
// safe host submission (answer_secret_request / decline fallback), input clearing on submit/unmount,
// and compact resolved summaries when already answered.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useId, useRef, useState, type Dispatch, type FormEvent, type RefObject, type SetStateAction } from "react";
import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
} from "@goat2/contracts";
import type { SecretRequestAnswer } from "@goat2/contracts-rs";
import { sanitizeAccessibleSecretLabel } from "@goat2/client";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { useProtectedSecret } from "../../lib/useProtectedSecret.ts";
import {
  CheckIcon,
  EyeIcon,
  EyeOffIcon,
  LockIcon,
  MinusIcon,
  ShieldCheckIcon,
} from "../solar";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { cn } from "../../lib/utils";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export type SecretRequestTurnItem = Extract<OrchestrationV2TurnItem, { type: "secret_request" }>;

export interface SecretRequestCardProps {
  readonly environmentId: EnvironmentId;
  readonly item: SecretRequestTurnItem;
  readonly visibility?: OrchestrationV2ProjectedTurnItem["visibility"];
  readonly layout?: "dock";
  readonly disabled?: boolean;
  readonly onSubmit?: (answer: SecretRequestAnswer) => Promise<void> | void;
  readonly onDecline?: () => Promise<void> | void;
}

const EMPTY_CARD = {
  number: "",
  expiryMonth: "",
  expiryYear: "",
  cvc: "",
  name: "",
};

const CARD_FIELDS: ReadonlyArray<
  readonly [keyof typeof EMPTY_CARD, WebTranslationKey, boolean, string]
> = [
  ["number", "secret.field.cardNumber", true, "cc-number"],
  ["expiryMonth", "secret.field.expiryMonth", false, "cc-exp-month"],
  ["expiryYear", "secret.field.expiryYear", false, "cc-exp-year"],
  ["cvc", "secret.field.cvc", true, "cc-csc"],
  ["name", "secret.field.nameOnCard", false, "cc-name"],
];

type ResolvedOutcome = "saved" | "declined" | "cancelled";

const RESOLVED_LABEL_KEYS: Readonly<Record<ResolvedOutcome, WebTranslationKey>> = {
  saved: "secret.resolved.saved",
  declined: "secret.resolved.declined",
  cancelled: "secret.resolved.cancelled",
};

const RESOLVED_BADGE_KEYS: Readonly<Record<ResolvedOutcome, WebTranslationKey>> = {
  saved: "secret.badge.saved",
  declined: "secret.badge.declined",
  cancelled: "secret.badge.cancelled",
};

interface SecretSubmitContext {
  readonly inFlightRef: RefObject<boolean>;
  readonly disabled: boolean;
  readonly onSubmit: SecretRequestCardProps["onSubmit"];
  readonly onDecline: SecretRequestCardProps["onDecline"];
  readonly sendViaHost: (answer: SecretRequestAnswer) => Promise<{ readonly ok: boolean } | undefined> | null;
  readonly clearSensitiveInputs: () => void;
  readonly t: ReturnType<typeof useWebT>;
  readonly setSubmitting: Dispatch<SetStateAction<boolean>>;
  readonly setError: Dispatch<SetStateAction<string | null>>;
  readonly setLocalOutcome: Dispatch<SetStateAction<ResolvedOutcome | null>>;
}

// Outside the component: React Compiler does not compile try/finally.
async function dispatchSecretSubmit(
  { inFlightRef, disabled, onSubmit, onDecline, sendViaHost, clearSensitiveInputs, t, setSubmitting, setError, setLocalOutcome }: SecretSubmitContext,
  answer: SecretRequestAnswer,
) {
  if (inFlightRef.current || disabled) return;
  inFlightRef.current = true;
  setSubmitting(true);
  setError(null);
  try {
    if (answer.type === "decline") {
      if (onDecline) {
        await onDecline();
      } else if (onSubmit) {
        await onSubmit(answer);
      } else {
        const result = await sendViaHost(answer);
        if (result && !result.ok) {
          setError(t("secret.error.decline"));
          return;
        }
      }
      clearSensitiveInputs();
      setLocalOutcome("declined");
      return;
    }

    if (onSubmit) {
      await onSubmit(answer);
    } else {
      const result = await sendViaHost(answer);
      if (result && !result.ok) {
        setError(t("secret.error.save"));
        return;
      }
    }
    clearSensitiveInputs();
    setLocalOutcome("saved");
  } catch {
    // Never surface raw thrown error text here so a typed secret can never echo back into UI state.
    setError(
      answer.type === "decline" ? t("secret.error.decline") : t("secret.error.submit"),
    );
  } finally {
    inFlightRef.current = false;
    setSubmitting(false);
  }
}

export function SecretRequestCard(props: SecretRequestCardProps) {
  return (
    <SecretRequestCardContent
      key={`${props.environmentId}:${props.item.id}`}
      {...props}
    />
  );
}

function SecretRequestCardContent({
  item,
  visibility = "local",
  layout,
  disabled = false,
  onSubmit,
  onDecline,
}: SecretRequestCardProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [localOutcome, setLocalOutcome] = useState<ResolvedOutcome | null>(null);
  const [secret, setSecret] = useState("");
  const [username, setUsername] = useState("");
  const [setupKey, setSetupKey] = useState("");
  const [cardValues, setCardValues] = useState(EMPTY_CARD);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const resolvedOutcome: ResolvedOutcome | null =
    localOutcome ?? (item.secretStatus !== "pending" ? item.secretStatus : null);
  const protectedSecret = useProtectedSecret({
    active: resolvedOutcome === null && visibility === "local" && !disabled,
  });
  const showSecret = protectedSecret.revealed;
  const revealDisabled = submitting || (!showSecret && !protectedSecret.armed);
  const imeForm = useImeSafeFormProps({
    onBlur(event) {
      if (showSecret && !event.currentTarget.contains(event.relatedTarget as Node | null)) {
        protectedSecret.mask();
      }
    },
  });

  const formRef = useRef<HTMLFormElement | null>(null);
  const inFlightRef = useRef(false);

  const secretId = useId();
  const usernameId = useId();
  const setupKeyId = useId();
  const privacyId = useId();
  const errorId = useId();

  // ratchet-allow react-effect-hooks -- Clears sensitive DOM input values on unmount so credentials never linger in detached nodes.
  useEffect(() => {
    const form = formRef.current;
    return () => {
      if (!form) return;
      for (const input of form.querySelectorAll("input")) {
        input.value = "";
      }
    };
  }, []);

  const clearSensitiveInputs = () => {
    setSecret("");
    protectedSecret.mask();
    setUsername("");
    setSetupKey("");
    setCardValues(EMPTY_CARD);
    if (formRef.current) {
      for (const input of formRef.current.querySelectorAll("input")) {
        input.value = "";
      }
    }
  };

  const privacyText =
    item.delivery === "file"
      ? t("secret.privacy.file")
      : item.siteOrigin
        ? t("secret.privacy.siteOrigin", { origin: item.siteOrigin })
        : t("secret.privacy.default");

  const safeCardLabel = sanitizeAccessibleSecretLabel(
    item.label,
    t("secret.badge.secret"),
    secret,
  );

  if (resolvedOutcome !== null) {
    const isSaved = resolvedOutcome === "saved";
    return (
      <section
        aria-label={item.label}
        data-secret-request-card=""
        data-secret-request-status={resolvedOutcome}
        data-v2-item-type="secret_request"
        className="flex min-w-0 items-center justify-between gap-2 rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3 py-2 text-xs text-muted-foreground"
      >
        <div className="flex min-w-0 items-center gap-2">
          {isSaved ? (
            <CheckIcon aria-hidden="true" className="size-3.5 shrink-0 text-success" />
          ) : (
            <MinusIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          )}
          <span className="min-w-0 truncate font-medium text-foreground/90">{item.label}</span>
          <span aria-hidden="true">·</span>
          <span>{t(RESOLVED_LABEL_KEYS[resolvedOutcome])}</span>
        </div>
        <Badge size="sm" variant={isSaved ? "success" : "secondary"}>
          {t(RESOLVED_BADGE_KEYS[resolvedOutcome])}
        </Badge>
      </section>
    );
  }

  if (visibility !== "local") {
    return (
      <section
        aria-label={item.label}
        data-secret-request-card=""
        data-secret-request-status="pending-elsewhere"
        data-v2-item-type="secret_request"
        className="flex min-w-0 items-center gap-2 rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3 py-2 text-xs text-muted-foreground"
      >
        <LockIcon aria-hidden="true" className="size-3.5 shrink-0" />
        <span className="min-w-0 truncate font-medium text-foreground/90">{item.label}</span>
        <span aria-hidden="true">·</span>
        <span>{t("secret.pendingElsewhere")}</span>
      </section>
    );
  }

  const isLogin = item.requestKind === "login";
  const isCard = item.requestKind === "card";
  const canInteract = !disabled && Boolean(onSubmit || onDecline || client);

  const buildAnswer = (): SecretRequestAnswer | null => {
    if (isCard) {
      const number = cardValues.number.trim();
      const expiryMonth = cardValues.expiryMonth.trim();
      const expiryYear = cardValues.expiryYear.trim();
      const cvc = cardValues.cvc.trim();
      const name = cardValues.name.trim();
      if (!number || !expiryMonth || !expiryYear || !cvc || !name) return null;
      return { type: "save_card", number, expiryMonth, expiryYear, cvc, name };
    }
    if (isLogin) {
      const trimmedUser = username.trim();
      if (!trimmedUser || secret.length === 0) return null;
      const trimmedKey = setupKey.trim();
      return {
        type: "save_login",
        username: trimmedUser,
        password: secret,
        ...(trimmedKey ? { authenticatorSetupKey: trimmedKey } : {}),
      };
    }
    if (secret.length === 0) return null;
    return { type: "save", secret };
  };

  const canSubmit = !submitting && canInteract && buildAnswer() !== null;

  const sendViaHost = (answer: SecretRequestAnswer) => {
    if (!client) return null;
    if (typeof client.answerSecretRequest === "function") {
      return client.answerSecretRequest({
        threadId: item.threadId,
        requestId: item.id,
        answer,
      });
    }
    return client.command({
      type: "answer_secret_request",
      threadId: item.threadId,
      requestId: item.id,
      answer,
    });
  };

  const dispatchSubmit = (answer: SecretRequestAnswer) =>
    dispatchSecretSubmit({ inFlightRef, disabled, onSubmit, onDecline, sendViaHost, clearSensitiveInputs, t, setSubmitting, setError, setLocalOutcome }, answer);

  const handleFormSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const answer = buildAnswer();
    if (!answer) return;
    void dispatchSubmit(answer);
  };

  const describedBy = error !== null ? `${privacyId} ${errorId}` : privacyId;

  return (
    <form
      ref={formRef}
      aria-label={safeCardLabel}
      data-secret-request-card=""
      data-secret-request-status="pending"
      data-protected-secret={protectedSecret.phase}
      data-v2-item-type="secret_request"
      {...imeForm}
      onSubmit={handleFormSubmit}
      className={cn(
        "min-w-0 space-y-2.5 text-foreground",
        layout === "dock"
          ? "w-full px-3 py-2.5"
          : "rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3.5 py-3",
      )}
    >
      <div className="flex items-start gap-2.5">
        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg bg-(--surface-row-hover) text-muted-foreground">
          <LockIcon aria-hidden="true" className="size-3.5" />
        </span>
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-1.5">
            {isCard || isLogin ? (
              <h3 className="text-sm font-semibold text-foreground">{item.label}</h3>
            ) : (
              <label htmlFor={secretId} className="text-sm font-semibold text-foreground">
                {item.label}
              </label>
            )}
            <Badge size="sm" variant="info">
              {isCard
                ? t("secret.badge.card")
                : isLogin
                  ? t("secret.badge.login")
                  : t("secret.badge.secret")}
            </Badge>
          </div>
          {item.reason.trim() ? (
            <p className="text-xs leading-relaxed text-muted-foreground">{item.reason}</p>
          ) : null}
        </div>
      </div>

      {isCard ? (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
          {CARD_FIELDS.map(([key, labelKey, masked, autoCompleteToken]) => (
            <div key={key} className={key === "number" || key === "name" ? "sm:col-span-2" : undefined}>
              <label htmlFor={`${secretId}-${key}`} className="mb-1 block text-xs text-muted-foreground">
                {t(labelKey)}
              </label>
              <Input
                id={`${secretId}-${key}`}
                type={masked && !showSecret ? "password" : "text"}
                autoComplete={autoCompleteToken}
                autoCorrect="off"
                autoCapitalize="off"
                spellCheck={false}
                value={cardValues[key]}
                disabled={!canInteract || submitting}
                onCopy={masked ? (event) => event.preventDefault() : undefined}
                onCut={masked ? (event) => event.preventDefault() : undefined}
                onChange={(event) => {
                  const next = event.currentTarget.value;
                  setCardValues((prev) => ({ ...prev, [key]: next }));
                }}
              />
            </div>
          ))}
        </div>
      ) : isLogin ? (
        <div className="flex min-w-0 flex-col gap-2">
          <div>
            <label htmlFor={usernameId} className="mb-1 block text-xs text-muted-foreground">
              {t("secret.field.username")}
            </label>
            <Input
              id={usernameId}
              type="text"
              autoComplete="username"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              value={username}
              disabled={!canInteract || submitting}
              onChange={(event) => setUsername(event.currentTarget.value)}
            />
          </div>
          <div>
            <label htmlFor={secretId} className="mb-1 block text-xs text-muted-foreground">
              {t("secret.field.password")}
            </label>
            <div className="flex items-center gap-1.5">
              <div className="min-w-0 flex-1">
                <Input
                  id={secretId}
                  type={showSecret ? "text" : "password"}
                  autoComplete="current-password"
                  autoCorrect="off"
                  autoCapitalize="off"
                  spellCheck={false}
                  value={secret}
                  disabled={!canInteract || submitting}
                  aria-invalid={error !== null || undefined}
                  aria-describedby={describedBy}
                  onCopy={(event) => event.preventDefault()}
                  onCut={(event) => event.preventDefault()}
                  onChange={(event) => setSecret(event.currentTarget.value)}
                />
              </div>
              <Button
                type="button"
                size="xs"
                variant="outline"
                aria-label={showSecret ? t("secret.action.hideSecretAria") : t("secret.action.showSecretAria")}
                aria-pressed={showSecret}
                data-protected-arming={!showSecret && !protectedSecret.armed ? "true" : undefined}
                disabled={revealDisabled}
                onClick={protectedSecret.toggleReveal}
              >
                {showSecret ? (
                  <EyeOffIcon aria-hidden="true" className="size-3.5" />
                ) : (
                  <EyeIcon aria-hidden="true" className="size-3.5" />
                )}
                <span>{showSecret ? t("secret.action.hide") : t("secret.action.show")}</span>
              </Button>
            </div>
          </div>
          <div>
            <label htmlFor={setupKeyId} className="mb-1 block text-xs text-muted-foreground">
              {t("secret.field.authenticatorSetupKey")}
            </label>
            <Input
              id={setupKeyId}
              type={showSecret ? "text" : "password"}
              autoComplete="one-time-code"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              value={setupKey}
              disabled={!canInteract || submitting}
              onCopy={(event) => event.preventDefault()}
              onCut={(event) => event.preventDefault()}
              onChange={(event) => setSetupKey(event.currentTarget.value)}
            />
          </div>
        </div>
      ) : (
        <div className="flex min-w-0 items-center gap-1.5">
          <div className="min-w-0 flex-1">
            <Input
              id={secretId}
              type={showSecret ? "text" : "password"}
              autoComplete="current-password"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              placeholder={item.placeholder ?? t("secret.field.placeholder")}
              value={secret}
              disabled={!canInteract || submitting}
              aria-invalid={error !== null || undefined}
              aria-describedby={describedBy}
              onCopy={(event) => event.preventDefault()}
              onCut={(event) => event.preventDefault()}
              onChange={(event) => setSecret(event.currentTarget.value)}
            />
          </div>
          <Button
            type="button"
            size="xs"
            variant="outline"
            aria-label={showSecret ? t("secret.action.hideSecretAria") : t("secret.action.showSecretAria")}
            aria-pressed={showSecret}
            data-protected-arming={!showSecret && !protectedSecret.armed ? "true" : undefined}
            disabled={revealDisabled}
            onClick={protectedSecret.toggleReveal}
          >
            {showSecret ? (
              <EyeOffIcon aria-hidden="true" className="size-3.5" />
            ) : (
              <EyeIcon aria-hidden="true" className="size-3.5" />
            )}
            <span>{showSecret ? t("secret.action.hide") : t("secret.action.show")}</span>
          </Button>
        </div>
      )}

      {error !== null ? (
        <p id={errorId} role="alert" className="text-xs text-destructive">
          <HostErrorText message={error} />
        </p>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <p id={privacyId} className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
            <ShieldCheckIcon aria-hidden="true" className="size-3.5 shrink-0" />
            <span>{privacyText}</span>
          </p>
          {showSecret ? (
            <span
              data-protected-auto-hide=""
              className="rounded-md bg-(--surface-row-hover) px-1.5 py-0.5 text-xs tabular-nums text-muted-foreground"
            >
              {t("secret.status.autoHide", { seconds: protectedSecret.remainingAutoHideSeconds })}
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {isCard ? (
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              aria-label={showSecret ? t("secret.action.hideFieldsAria") : t("secret.action.showFieldsAria")}
              aria-pressed={showSecret}
              data-protected-arming={!showSecret && !protectedSecret.armed ? "true" : undefined}
              disabled={revealDisabled}
              onClick={protectedSecret.toggleReveal}
            >
              {showSecret ? t("secret.action.hide") : t("secret.action.show")}
            </Button>
          ) : null}
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            disabled={!canInteract || submitting}
            onClick={() => void dispatchSubmit({ type: "decline" })}
          >
            {t("secret.action.decline")}
          </Button>
          <Button type="submit" size="xs" variant="outline" disabled={!canSubmit}>
            {submitting ? t("secret.action.submitting") : t("secret.action.save")}
          </Button>
        </div>
      </div>
    </form>
  );
}
