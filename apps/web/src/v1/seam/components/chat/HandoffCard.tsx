import { HostErrorText } from "../../../../i18n/HostErrorText";
// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/HandoffCard.tsx @916b5cc.
// Renders human handoff cards in the timeline or dock with status badges, inherited-thread provenance,
// offline notices, and keyboard-accessible resolve/dismiss/withdraw controls.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, type Dispatch, type SetStateAction } from "react";
import { isHandoffPending, type EnvironmentId, type Handoff, type HandoffKind } from "@goat/contracts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { useProtectedSecret } from "../../../../lib/useProtectedSecret.ts";
import {
  CheckIcon,
  LockIcon,
  MonitorIcon,
  ShieldQuestionIcon,
  SmartphoneIcon,
  TerminalIcon,
  UserCheckIcon,
  WifiOffIcon,
  type IconComponent,
} from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import { cn } from "../../../lib/utils";
import { ProtectedSecretValue } from "./ProtectedSecretValue.tsx";

export type HandoffResolveAction = "accept" | "cancel";

/** Target path of a phone authentication wait (Face ID, Touch ID or passcode on a phone the agent drives). */
export const PHONE_HANDOFF_PATH = "handoff.phone";

export interface HandoffCardProps {
  readonly environmentId: EnvironmentId;
  readonly handoff: Handoff;
  readonly inherited: boolean;
  readonly layout?: "dock";
  readonly offline?: boolean;
  readonly location?: string | null;
  /** Optional sensitive token/device code displayed behind the 4-layer protected reveal & copy guard. */
  readonly sensitiveValue?: string | null;
  readonly sensitiveLabel?: string | null;
  readonly onTakeOver?: () => Promise<void> | void;
  readonly onResolve?: (outcome: HandoffResolveAction) => Promise<void> | void;
}

const SENSITIVE_HANDOFF_KINDS: ReadonlySet<HandoffKind> = new Set([
  "secret",
  "device_code",
  "mfa",
  "oauth",
]);

type DisplayState = Handoff["state"] | "withdrawn";

interface StatusMeta {
  readonly labelKey: WebTranslationKey;
  readonly variant: "info" | "success" | "warning" | "error" | "secondary";
}

const STATUS_META: Readonly<Record<DisplayState, StatusMeta>> = {
  pending: { labelKey: "handoff.status.pending", variant: "info" },
  opened: { labelKey: "handoff.status.opened", variant: "info" },
  completed: { labelKey: "handoff.status.completed", variant: "success" },
  declined: { labelKey: "handoff.status.declined", variant: "secondary" },
  withdrawn: { labelKey: "handoff.status.withdrawn", variant: "secondary" },
  cancelled: { labelKey: "handoff.status.cancelled", variant: "secondary" },
  expired: { labelKey: "handoff.status.expired", variant: "warning" },
  failed: { labelKey: "handoff.status.failed", variant: "error" },
};

const KIND_ICON: Readonly<Record<HandoffKind, IconComponent>> = {
  oauth: LockIcon,
  device_code: LockIcon,
  terminal: TerminalIcon,
  secret: LockIcon,
  approval: ShieldQuestionIcon,
  mfa: UserCheckIcon,
};

const KIND_LABEL_KEY: Readonly<Record<HandoffKind, WebTranslationKey>> = {
  oauth: "handoff.kind.oauth",
  device_code: "handoff.kind.device_code",
  terminal: "handoff.kind.terminal",
  secret: "handoff.kind.secret",
  approval: "handoff.kind.approval",
  mfa: "handoff.kind.mfa",
};

function outcomeToDisplayState(outcome: HandoffResolveAction): DisplayState {
  if (outcome === "accept") return "completed";
  return "declined";
}

interface HandoffActionContext {
  readonly handoff: Handoff;
  readonly offline: boolean;
  readonly onTakeOver: HandoffCardProps["onTakeOver"];
  readonly onResolve: HandoffCardProps["onResolve"];
  readonly client: ReturnType<typeof useOptionalHostClient>;
  readonly t: ReturnType<typeof useWebT>;
  readonly pendingAction: HandoffResolveAction | "take_over" | null;
  readonly canAct: boolean;
  readonly setPendingAction: Dispatch<SetStateAction<HandoffResolveAction | "take_over" | null>>;
  readonly setError: Dispatch<SetStateAction<string | null>>;
  readonly setFeedback: Dispatch<SetStateAction<string | null>>;
  readonly setResolvedState: Dispatch<SetStateAction<DisplayState | null>>;
}

// The card's async handlers live outside the component: React Compiler does not compile try/finally.
async function takeOverHandoff({ onTakeOver, pendingAction, offline, t, setPendingAction, setError, setFeedback }: HandoffActionContext) {
  if (!onTakeOver || pendingAction !== null || offline) return;
  setPendingAction("take_over");
  setError(null);
  setFeedback(null);
  try {
    await onTakeOver();
    setFeedback(t("handoff.feedback.takenOver"));
  } catch (err: unknown) {
    setError(
      err instanceof Error && err.message.trim() ? err.message : t("handoff.error.takeOver"),
    );
  } finally {
    setPendingAction(null);
  }
}

async function resolveHandoff(
  { handoff, offline, onResolve, client, t, pendingAction, canAct, setPendingAction, setError, setFeedback, setResolvedState }: HandoffActionContext,
  outcome: HandoffResolveAction,
) {
  if (pendingAction !== null || offline || !canAct) return;
  setPendingAction(outcome);
  setError(null);
  setFeedback(null);
  try {
    if (onResolve) {
      await onResolve(outcome);
    } else if (client) {
      const result = await client.command({
        type: "resolve_request",
        threadId: handoff.requestedBy.threadId,
        requestId: handoff.handoffId,
        outcome,
      });
      if (!result.ok) {
        setError(result.error?.message || t("handoff.error.update"));
        return;
      }
    }
    setResolvedState(outcomeToDisplayState(outcome));
    const phone = handoff.target.path === PHONE_HANDOFF_PATH;
    setFeedback(
      outcome === "accept"
        ? t(phone ? "handoff.feedback.resumed" : "handoff.feedback.completed")
        : t(phone ? "handoff.feedback.stopped" : "handoff.feedback.dismissed"),
    );
  } catch (err: unknown) {
    setError(err instanceof Error && err.message.trim() ? err.message : t("handoff.error.update"));
  } finally {
    setPendingAction(null);
  }
}

export function HandoffCard(props: HandoffCardProps) {
  return (
    <HandoffCardContent
      key={`${props.environmentId}:${props.handoff.handoffId}`}
      {...props}
    />
  );
}

function HandoffCardContent({
  handoff,
  inherited,
  layout,
  offline = false,
  location,
  sensitiveValue,
  sensitiveLabel,
  onTakeOver,
  onResolve,
}: HandoffCardProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [resolvedState, setResolvedState] = useState<DisplayState | null>(null);
  const [pendingAction, setPendingAction] = useState<HandoffResolveAction | "take_over" | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const effectiveState: DisplayState = resolvedState ?? handoff.state;
  const knownStatus = effectiveState in STATUS_META ? STATUS_META[effectiveState] : null;
  const statusLabel = knownStatus ? t(knownStatus.labelKey) : effectiveState;
  const statusVariant = knownStatus?.variant ?? "secondary";
  const isPending =
    resolvedState === null && isHandoffPending(handoff.state);
  const isPhone = handoff.target.path === PHONE_HANDOFF_PATH;
  const requiresClickjackArming = isPending && !isPhone && SENSITIVE_HANDOFF_KINDS.has(handoff.kind);
  const protectedAction = useProtectedSecret({ active: requiresClickjackArming });
  const confirmArmed = !requiresClickjackArming || protectedAction.armed;
  const canAct = Boolean(onResolve || client);
  const Icon = isPhone
    ? SmartphoneIcon
    : handoff.target.path === "computer_use.grant"
      ? MonitorIcon
      : (KIND_ICON[handoff.kind] ?? UserCheckIcon);
  const kindLabel = t(isPhone ? "handoff.kind.phone" : (KIND_LABEL_KEY[handoff.kind] ?? "handoff.kind.default"));
  const acceptLabel = isPhone
    ? t(pendingAction === "accept" ? "handoff.action.resuming" : "handoff.action.resume")
    : t(pendingAction === "accept" ? "handoff.action.completing" : "handoff.action.complete");
  const cancelLabel = isPhone
    ? t(pendingAction === "cancel" ? "handoff.action.stopping" : "handoff.action.stop")
    : t(pendingAction === "cancel" ? "handoff.action.dismissing" : "handoff.action.dismiss");

  const action = { handoff, offline, onTakeOver, onResolve, client, t, pendingAction, canAct, setPendingAction, setError, setFeedback, setResolvedState };
  const handleTakeOver = () => takeOverHandoff(action);
  const handleAction = (outcome: HandoffResolveAction) => resolveHandoff(action, outcome);

  const apps = handoff.apps ?? [];
  const reasonText = handoff.reason.trim();
  const locationText = location?.trim() ?? "";
  const sensitiveText = sensitiveValue?.trim() ?? "";
  const resultNote = feedback ?? (handoff.resultMessage?.trim() || null);

  return (
    <section
      aria-label={handoff.title}
      data-handoff-card=""
      data-handoff-id={handoff.handoffId}
      data-handoff-state={effectiveState}
      data-v2-item-type="human_handoff"
      className={cn(
        "min-w-0 text-foreground",
        layout === "dock"
          ? "w-full px-3 py-2.5"
          : "rounded-xl border border-border/70 bg-card/50 px-3.5 py-3 shadow-xs",
      )}
    >
      <div className="flex items-start gap-2.5">
        <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-background text-muted-foreground">
          {effectiveState === "completed" ? (
            <CheckIcon aria-hidden="true" className="size-3.5 text-success" />
          ) : (
            <Icon aria-hidden="true" className="size-3.5" />
          )}
        </span>
        <div className="min-w-0 flex-1 space-y-1.5">
          <div className="flex flex-wrap items-center gap-1.5">
            <h3 className="min-w-0 truncate text-sm font-medium text-foreground">
              {handoff.title}
            </h3>
            <Badge size="sm" variant={statusVariant} data-handoff-status-badge="">
              {statusLabel}
            </Badge>
            <span className="text-2xs text-muted-foreground">{kindLabel}</span>
          </div>

          {inherited ? (
            <p
              data-handoff-inherited=""
              className="text-2xs text-muted-foreground"
            >
              {t("handoff.inherited")}
            </p>
          ) : null}

          {locationText && locationText !== reasonText ? (
            <p data-handoff-location="" className="text-xs text-muted-foreground">
              {locationText}
            </p>
          ) : null}

          {reasonText ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              {reasonText}
            </p>
          ) : null}

          {isPending && sensitiveText.length > 0 ? (
            <ProtectedSecretValue
              value={sensitiveText}
              label={sensitiveLabel ?? kindLabel}
              allowCopy
              disabled={offline || pendingAction !== null}
            />
          ) : null}

          {handoff.computerUseForeground?.purpose ? (
            <p className="text-xs text-muted-foreground">
              {t("handoff.desktopAccess", { purpose: handoff.computerUseForeground.purpose })}
            </p>
          ) : null}

          {apps.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1 pt-0.5">
              {apps.map((app) => (
                <span
                  key={app}
                  className="rounded-md border border-border/70 bg-background px-1.5 py-0.5 text-2xs text-muted-foreground"
                >
                  {app}
                </span>
              ))}
            </div>
          ) : null}

          {offline ? (
            <div
              role="status"
              data-handoff-offline=""
              className="flex items-center gap-1.5 rounded-lg border border-warning/30 bg-warning/8 px-2.5 py-1.5 text-xs text-warning-foreground"
            >
              <WifiOffIcon aria-hidden="true" className="size-3.5 shrink-0" />
              <span>{t("handoff.offline")}</span>
            </div>
          ) : null}

          {error !== null ? (
            <p role="alert" className="text-xs text-destructive">
              <HostErrorText message={error} />
            </p>
          ) : null}

          {resultNote !== null ? (
            <p role="status" data-handoff-feedback="" className="text-xs text-muted-foreground">
              {resultNote}
            </p>
          ) : null}

          {isPending && (canAct || onTakeOver) ? (
            <div className="flex flex-wrap items-center gap-1.5 pt-1">
              {onTakeOver ? (
                <Button
                  type="button"
                  size="xs"
                  variant="default"
                  data-handoff-take-over=""
                  data-protected-arming={!confirmArmed ? "true" : undefined}
                  disabled={offline || pendingAction !== null || !confirmArmed}
                  onClick={() => void handleTakeOver()}
                >
                  {pendingAction === "take_over"
                    ? t("handoff.action.takingOver")
                    : t("handoff.action.takeOver")}
                </Button>
              ) : null}
              {canAct ? (
                <>
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    data-protected-arming={!confirmArmed ? "true" : undefined}
                    disabled={offline || pendingAction !== null || !confirmArmed}
                    onClick={() => void handleAction("accept")}
                  >
                    {acceptLabel}
                  </Button>
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    disabled={offline || pendingAction !== null}
                    onClick={() => void handleAction("cancel")}
                  >
                    {cancelLabel}
                  </Button>
                </>
              ) : null}
            </div>
          ) : null}
        </div>
      </div>
    </section>
  );
}
