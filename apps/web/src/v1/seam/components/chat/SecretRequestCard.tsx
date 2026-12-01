// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/SecretRequestCard.tsx @916b5cc.
// Renders secret, login, OTP, and payment card requests with masked password inputs, show/hide toggles,
// safe host submission (answer_secret_request / decline fallback), input clearing on submit/unmount,
// and compact resolved summaries when already answered.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
} from "@goat/contracts";
import type { SecretRequestAnswer } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import {
  CheckIcon,
  EyeIcon,
  EyeOffIcon,
  LockIcon,
  MinusIcon,
  ShieldCheckIcon,
} from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import { Input } from "../../../components/ui/input";

export type SecretRequestTurnItem = Extract<OrchestrationV2TurnItem, { type: "secret_request" }>;

export interface SecretRequestCardProps {
  readonly environmentId: EnvironmentId;
  readonly item: SecretRequestTurnItem;
  readonly visibility?: OrchestrationV2ProjectedTurnItem["visibility"];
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

const CARD_FIELDS = [
  ["number", "Card number", true],
  ["expiryMonth", "Expiry month", false],
  ["expiryYear", "Expiry year", false],
  ["cvc", "CVC", true],
  ["name", "Name on card", false],
] as const;

type ResolvedOutcome = "saved" | "declined" | "cancelled";

function resolvedLabel(outcome: ResolvedOutcome): string {
  if (outcome === "saved") return "Saved securely";
  if (outcome === "declined") return "Declined";
  return "Cancelled";
}

function privacyNote(item: SecretRequestTurnItem): string {
  if (item.delivery === "file") {
    return "Stored in an owner-only file and never logged in the transcript.";
  }
  if (item.siteOrigin) {
    return `Scoped to ${item.siteOrigin} and never written to the transcript.`;
  }
  return "Value is masked and never written to the conversation transcript.";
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
  onSubmit,
  onDecline,
}: SecretRequestCardProps) {
  const client = useOptionalHostClient();
  const [localOutcome, setLocalOutcome] = useState<ResolvedOutcome | null>(null);
  const [secret, setSecret] = useState("");
  const [showSecret, setShowSecret] = useState(false);
  const [username, setUsername] = useState("");
  const [setupKey, setSetupKey] = useState("");
  const [cardValues, setCardValues] = useState(EMPTY_CARD);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
    setShowSecret(false);
    setUsername("");
    setSetupKey("");
    setCardValues(EMPTY_CARD);
    if (formRef.current) {
      for (const input of formRef.current.querySelectorAll("input")) {
        input.value = "";
      }
    }
  };

  const resolvedOutcome: ResolvedOutcome | null =
    localOutcome ?? (item.secretStatus !== "pending" ? item.secretStatus : null);

  if (resolvedOutcome !== null) {
    const isSaved = resolvedOutcome === "saved";
    return (
      <section
        aria-label={item.label}
        data-secret-request-card=""
        data-secret-request-status={resolvedOutcome}
        data-v2-item-type="secret_request"
        className="flex min-w-0 items-center justify-between gap-2 rounded-lg border border-border/60 bg-card/40 px-3 py-2 text-xs text-muted-foreground"
      >
        <div className="flex min-w-0 items-center gap-2">
          {isSaved ? (
            <CheckIcon aria-hidden="true" className="size-3.5 shrink-0 text-success" />
          ) : (
            <MinusIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          )}
          <span className="min-w-0 truncate font-medium text-foreground/90">{item.label}</span>
          <span aria-hidden="true">·</span>
          <span>{resolvedLabel(resolvedOutcome)}</span>
        </div>
        <Badge size="sm" variant={isSaved ? "success" : "secondary"}>
          {isSaved ? "Saved" : resolvedOutcome === "declined" ? "Declined" : "Cancelled"}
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
        className="flex min-w-0 items-center gap-2 rounded-lg border border-border/60 bg-card/40 px-3 py-2 text-xs text-muted-foreground"
      >
        <LockIcon aria-hidden="true" className="size-3.5 shrink-0" />
        <span className="min-w-0 truncate font-medium text-foreground/90">{item.label}</span>
        <span aria-hidden="true">·</span>
        <span>Pending in original thread</span>
      </section>
    );
  }

  const isLogin = item.requestKind === "login";
  const isCard = item.requestKind === "card";
  const canInteract = Boolean(onSubmit || onDecline || client);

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

  const dispatchSubmit = async (answer: SecretRequestAnswer) => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    setSubmitting(true);
    setError(null);
    try {
      if (answer.type === "decline") {
        if (onDecline) {
          await onDecline();
        } else if (onSubmit) {
          await onSubmit(answer);
        } else if (client) {
          const result = await client.command({
            type: "answer_secret_request",
            threadId: item.threadId,
            requestId: item.id,
            answer,
          });
          if (!result.ok) {
            setError("Could not decline secret request. Try again.");
            return;
          }
        }
        clearSensitiveInputs();
        setLocalOutcome("declined");
        return;
      }

      if (onSubmit) {
        await onSubmit(answer);
      } else if (client) {
        const result = await client.command({
          type: "answer_secret_request",
          threadId: item.threadId,
          requestId: item.id,
          answer,
        });
        if (!result.ok) {
          setError("Could not save secret securely. Try again.");
          return;
        }
      }
      clearSensitiveInputs();
      setLocalOutcome("saved");
    } catch {
      // Never surface raw thrown error text here so a typed secret can never echo back into UI state.
      setError(
        answer.type === "decline"
          ? "Could not decline secret request. Try again."
          : "Could not submit secret request. Try again.",
      );
    } finally {
      inFlightRef.current = false;
      setSubmitting(false);
    }
  };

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
      aria-label={item.label}
      data-secret-request-card=""
      data-secret-request-status="pending"
      data-v2-item-type="secret_request"
      onSubmit={handleFormSubmit}
      className="min-w-0 space-y-2.5 rounded-xl border border-border/70 bg-card/50 px-3.5 py-3 text-foreground shadow-xs"
    >
      <div className="flex items-start gap-2.5">
        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-background text-muted-foreground">
          <LockIcon aria-hidden="true" className="size-3.5" />
        </span>
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <label htmlFor={isLogin ? usernameId : secretId} className="text-sm font-medium text-foreground">
              {item.label}
            </label>
            <Badge size="sm" variant="info">
              {isCard ? "Card" : isLogin ? "Credentials" : "Secret"}
            </Badge>
          </div>
          {item.reason.trim() ? (
            <p className="text-xs leading-relaxed text-muted-foreground">{item.reason}</p>
          ) : null}
        </div>
      </div>

      {isCard ? (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
          {CARD_FIELDS.map(([key, label, masked]) => (
            <div key={key} className={key === "number" || key === "name" ? "sm:col-span-2" : undefined}>
              <label htmlFor={`${secretId}-${key}`} className="mb-1 block text-xs text-muted-foreground">
                {label}
              </label>
              <Input
                id={`${secretId}-${key}`}
                type={masked && !showSecret ? "password" : "text"}
                autoComplete="off"
                autoCorrect="off"
                autoCapitalize="off"
                spellCheck={false}
                data-1p-ignore
                data-lpignore="true"
                data-bwignore
                value={cardValues[key]}
                disabled={!canInteract || submitting}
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
              Username
            </label>
            <Input
              id={usernameId}
              type="text"
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              data-1p-ignore
              data-lpignore="true"
              data-bwignore
              value={username}
              disabled={!canInteract || submitting}
              onChange={(event) => setUsername(event.currentTarget.value)}
            />
          </div>
          <div>
            <label htmlFor={secretId} className="mb-1 block text-xs text-muted-foreground">
              Password
            </label>
            <div className="flex items-center gap-1.5">
              <div className="min-w-0 flex-1">
                <Input
                  id={secretId}
                  type={showSecret ? "text" : "password"}
                  autoComplete="off"
                  autoCorrect="off"
                  autoCapitalize="off"
                  spellCheck={false}
                  data-1p-ignore
                  data-lpignore="true"
                  data-bwignore
                  value={secret}
                  disabled={!canInteract || submitting}
                  aria-invalid={error !== null || undefined}
                  aria-describedby={describedBy}
                  onChange={(event) => setSecret(event.currentTarget.value)}
                />
              </div>
              <Button
                type="button"
                size="xs"
                variant="outline"
                aria-label={showSecret ? "Hide secret" : "Show secret"}
                aria-pressed={showSecret}
                disabled={submitting}
                onClick={() => setShowSecret((prev) => !prev)}
              >
                {showSecret ? (
                  <EyeOffIcon aria-hidden="true" className="size-3.5" />
                ) : (
                  <EyeIcon aria-hidden="true" className="size-3.5" />
                )}
                <span>{showSecret ? "Hide" : "Show"}</span>
              </Button>
            </div>
          </div>
          <div>
            <label htmlFor={setupKeyId} className="mb-1 block text-xs text-muted-foreground">
              Authenticator setup key (optional)
            </label>
            <Input
              id={setupKeyId}
              type={showSecret ? "text" : "password"}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              data-1p-ignore
              data-lpignore="true"
              data-bwignore
              value={setupKey}
              disabled={!canInteract || submitting}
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
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              data-1p-ignore
              data-lpignore="true"
              data-bwignore
              placeholder={item.placeholder ?? "Enter secret value"}
              value={secret}
              disabled={!canInteract || submitting}
              aria-invalid={error !== null || undefined}
              aria-describedby={describedBy}
              onChange={(event) => setSecret(event.currentTarget.value)}
            />
          </div>
          <Button
            type="button"
            size="xs"
            variant="outline"
            aria-label={showSecret ? "Hide secret" : "Show secret"}
            aria-pressed={showSecret}
            disabled={submitting}
            onClick={() => setShowSecret((prev) => !prev)}
          >
            {showSecret ? (
              <EyeOffIcon aria-hidden="true" className="size-3.5" />
            ) : (
              <EyeIcon aria-hidden="true" className="size-3.5" />
            )}
            <span>{showSecret ? "Hide" : "Show"}</span>
          </Button>
        </div>
      )}

      {error !== null ? (
        <p id={errorId} role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
        <p id={privacyId} className="flex min-w-0 items-center gap-1.5 text-2xs text-muted-foreground">
          <ShieldCheckIcon aria-hidden="true" className="size-3.5 shrink-0" />
          <span>{privacyNote(item)}</span>
        </p>
        <div className="flex shrink-0 items-center gap-1.5">
          {isCard ? (
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              aria-label={showSecret ? "Hide sensitive fields" : "Show sensitive fields"}
              aria-pressed={showSecret}
              disabled={submitting}
              onClick={() => setShowSecret((prev) => !prev)}
            >
              {showSecret ? "Hide" : "Show"}
            </Button>
          ) : null}
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            disabled={!canInteract || submitting}
            onClick={() => void dispatchSubmit({ type: "decline" })}
          >
            Decline
          </Button>
          <Button type="submit" size="xs" variant="outline" disabled={!canSubmit}>
            {submitting ? "Submitting..." : "Save securely"}
          </Button>
        </div>
      </div>
    </form>
  );
}
