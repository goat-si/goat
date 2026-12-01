// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/HandoffCard.tsx @916b5cc.
// Renders human handoff cards in the timeline or dock with status badges, inherited-thread provenance,
// offline notices, and keyboard-accessible resolve/dismiss/withdraw controls.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState } from "react";
import { isHandoffPending, type EnvironmentId, type Handoff, type HandoffKind } from "@goat/contracts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import {
  CheckIcon,
  LockIcon,
  MonitorIcon,
  ShieldQuestionIcon,
  TerminalIcon,
  UserCheckIcon,
  WifiOffIcon,
  type IconComponent,
} from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import { cn } from "../../../lib/utils";

export type HandoffResolveAction = "accept" | "cancel";

export interface HandoffCardProps {
  readonly environmentId: EnvironmentId;
  readonly handoff: Handoff;
  readonly inherited: boolean;
  readonly layout?: "dock";
  readonly offline?: boolean;
  readonly onResolve?: (outcome: HandoffResolveAction) => Promise<void> | void;
}

type DisplayState = Handoff["state"] | "withdrawn";

interface StatusMeta {
  readonly label: string;
  readonly variant: "info" | "success" | "warning" | "error" | "secondary";
}

const STATUS_META: Readonly<Record<DisplayState, StatusMeta>> = {
  pending: { label: "Pending", variant: "info" },
  opened: { label: "In progress", variant: "info" },
  completed: { label: "Completed", variant: "success" },
  declined: { label: "Dismissed", variant: "secondary" },
  withdrawn: { label: "Withdrawn", variant: "secondary" },
  cancelled: { label: "Withdrawn", variant: "secondary" },
  expired: { label: "Expired", variant: "warning" },
  failed: { label: "Failed", variant: "error" },
};

const KIND_ICON: Readonly<Record<HandoffKind, IconComponent>> = {
  oauth: LockIcon,
  device_code: LockIcon,
  terminal: TerminalIcon,
  secret: LockIcon,
  approval: ShieldQuestionIcon,
  mfa: UserCheckIcon,
};

const KIND_LABEL: Readonly<Record<HandoffKind, string>> = {
  oauth: "Sign-in handoff",
  device_code: "Device verification",
  terminal: "Terminal handoff",
  secret: "Secret handoff",
  approval: "Approval handoff",
  mfa: "Verification handoff",
};

function statusMetaFor(state: string): StatusMeta {
  if (state in STATUS_META) {
    return STATUS_META[state as DisplayState];
  }
  return { label: state, variant: "secondary" };
}

function outcomeToDisplayState(outcome: HandoffResolveAction): DisplayState {
  if (outcome === "accept") return "completed";
  return "declined";
}

function outcomeFeedbackMessage(outcome: HandoffResolveAction): string {
  if (outcome === "accept") return "Handoff marked complete.";
  return "Handoff dismissed.";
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
  onResolve,
}: HandoffCardProps) {
  const client = useOptionalHostClient();
  const [resolvedState, setResolvedState] = useState<DisplayState | null>(null);
  const [pendingAction, setPendingAction] = useState<HandoffResolveAction | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const effectiveState: DisplayState = resolvedState ?? handoff.state;
  const statusMeta = statusMetaFor(effectiveState);
  const isPending =
    resolvedState === null && isHandoffPending(handoff.state);
  const canAct = Boolean(onResolve || client);
  const Icon =
    handoff.target.path === "computer_use.grant"
      ? MonitorIcon
      : (KIND_ICON[handoff.kind] ?? UserCheckIcon);
  const kindLabel = KIND_LABEL[handoff.kind] ?? "Human handoff";

  const handleAction = async (outcome: HandoffResolveAction) => {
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
          setError(result.error?.message || "Could not update handoff.");
          return;
        }
      }
      setResolvedState(outcomeToDisplayState(outcome));
      setFeedback(outcomeFeedbackMessage(outcome));
    } catch (err: unknown) {
      setError(err instanceof Error && err.message.trim() ? err.message : "Could not update handoff.");
    } finally {
      setPendingAction(null);
    }
  };

  const apps = handoff.apps ?? [];
  const reasonText = handoff.reason.trim();
  const resultNote = feedback ?? (handoff.resultMessage?.trim() || null);

  return (
    <section
      aria-label={handoff.title}
      data-handoff-card=""
      data-handoff-id={handoff.handoffId}
      data-handoff-state={effectiveState}
      data-v2-item-type="human_handoff"
      className={cn(
        "min-w-0 rounded-xl border border-border/70 bg-card/50 text-foreground",
        layout === "dock" ? "px-3 py-2.5" : "px-3.5 py-3 shadow-xs",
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
            <Badge size="sm" variant={statusMeta.variant} data-handoff-status-badge="">
              {statusMeta.label}
            </Badge>
            <span className="text-2xs text-muted-foreground">{kindLabel}</span>
          </div>

          {inherited ? (
            <p
              data-handoff-inherited=""
              className="text-2xs text-muted-foreground"
            >
              Inherited from parent thread
            </p>
          ) : null}

          {reasonText ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              {reasonText}
            </p>
          ) : null}

          {handoff.computerUseForeground?.purpose ? (
            <p className="text-xs text-muted-foreground">
              Desktop access: {handoff.computerUseForeground.purpose}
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
              <span>Host is offline. Handoff actions wait for reconnection.</span>
            </div>
          ) : null}

          {error !== null ? (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          ) : null}

          {resultNote !== null ? (
            <p role="status" data-handoff-feedback="" className="text-xs text-muted-foreground">
              {resultNote}
            </p>
          ) : null}

          {isPending && canAct ? (
            <div className="flex flex-wrap items-center gap-1.5 pt-1">
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={offline || pendingAction !== null}
                onClick={() => void handleAction("accept")}
              >
                {pendingAction === "accept" ? "Completing..." : "Mark complete"}
              </Button>
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={offline || pendingAction !== null}
                onClick={() => void handleAction("cancel")}
              >
                {pendingAction === "cancel" ? "Dismissing..." : "Dismiss"}
              </Button>
            </div>
          ) : null}
        </div>
      </div>
    </section>
  );
}
