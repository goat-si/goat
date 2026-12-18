import type { DeviceSummary, EnvironmentId, ThreadId } from "@goat2/contracts";
import { ArrowUpRightIcon as ArrowUpRight } from "~/components/solar";
import { type ReactNode, useState } from "react";
import { Button } from "~/components/ui/button";
import { Switch } from "~/components/ui/switch";
import { useWebT } from "~/device/webI18n";
import { formatEnvironmentQueryError } from "~/state/query";
import type { AtomCommandResult } from "~/lib/atomCommands.ts";
import { DeviceRuntimeAuthCard } from "../../device/DeviceAuthModal";

/** Holds one wait-for-authorization request's dismissal; its parent keys it by the request so a new request starts undismissed. */
function DismissibleAuthPrompt(props: {
  readonly reopenLabel: string;
  readonly children: (dismiss: () => void) => ReactNode;
}) {
  const [dismissed, setDismissed] = useState(false);
  if (dismissed) {
    return (
      <div className="border-b px-3 py-2">
        <Button variant="outline" size="sm" onClick={() => setDismissed(false)}>
          {props.reopenLabel}
        </Button>
      </div>
    );
  }
  return props.children(() => setDismissed(true));
}

export function DeviceRuntimeAuthBanner(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly device: DeviceSummary;
  readonly transport: "usb" | "wifi" | null;
  readonly reason: string;
  readonly canConfigure: boolean;
  readonly onList: () => Promise<AtomCommandResult<unknown, unknown>>;
  readonly onResumeIos: () => Promise<AtomCommandResult<unknown, unknown>>;
  readonly onPauseIos: () => Promise<AtomCommandResult<unknown, unknown>>;
  readonly onCloseSession: () => Promise<AtomCommandResult<unknown, unknown>>;
  readonly onClosed: () => void;
}) {
  const t = useWebT();
  const [pendingAction, setPendingAction] = useState<"resume" | "takeover" | "stop" | null>(null);
  const [error, setError] = useState<string | null>(null);
  return (
    <DismissibleAuthPrompt reopenLabel={t("deviceUi.reopenAuth", { device: props.device.name })}>
      {(dismiss) => (
        <div className="border-b p-3">
          <DeviceRuntimeAuthCard
            deviceName={props.device.name}
            platform={props.device.platform}
            transport={props.transport}
            reason={props.reason}
            canOperate={props.canConfigure}
            pendingAction={pendingAction}
            error={error}
            onDismiss={dismiss}
            onResume={async () => {
              setPendingAction("resume");
              setError(null);
              const result = await (props.device.platform === "android"
                ? props.onList()
                : props.onResumeIos()
              ).finally(() => setPendingAction(null));
              if (result._tag === "Failure") setError(formatEnvironmentQueryError(result.cause));
            }}
            onTakeOver={async () => {
              if (props.device.platform === "android") {
                setError(t("deviceUi.androidTakeoverUnavailable"));
                return;
              }
              setPendingAction("takeover");
              setError(null);
              const result = await props.onPauseIos().finally(() => setPendingAction(null));
              if (result._tag === "Failure") setError(formatEnvironmentQueryError(result.cause));
            }}
            onStop={async () => {
              setPendingAction("stop");
              setError(null);
              const result = await props.onCloseSession().finally(() => setPendingAction(null));
              if (result._tag === "Failure") setError(formatEnvironmentQueryError(result.cause));
              else props.onClosed();
            }}
          />
        </div>
      )}
    </DismissibleAuthPrompt>
  );
}

export function DeviceAgentAccessBar(props: {
  readonly threadProjectId: string | null | undefined;
  readonly projectOverride: boolean | undefined;
  readonly effectiveAgentAccess: boolean;
  readonly activeProjectGrantCount: number;
  readonly canConfigure: boolean;
  readonly configuringAgentAccess: boolean;
  readonly onOpenSettings: () => void;
  readonly onRevokeAllGrants: () => void;
  readonly onToggleAgentAccess: (checked: boolean) => void;
}) {
  const t = useWebT();
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-1.5 text-xs">
      <div className="flex min-w-0 items-center gap-2">
        <span className="font-medium text-foreground">
          {props.threadProjectId
            ? props.projectOverride !== undefined
              ? t("deviceUi.projectOverride")
              : t("deviceUi.projectAccess")
            : t("deviceUi.agentAccess")}
        </span>
        {!props.effectiveAgentAccess && props.activeProjectGrantCount > 0 ? (
          <span className="text-muted-foreground">
            ·{" "}
            {props.activeProjectGrantCount === 1
              ? t("deviceUi.projectGrantOne")
              : t("deviceUi.projectGrantMany", { count: props.activeProjectGrantCount })}
          </span>
        ) : null}
      </div>
      <div className="flex items-center gap-2">
        {/* GOAT 2: the Settings page the host's refusal names (Settings → Devices). */}
        <Button variant="ghost" size="xs" onClick={props.onOpenSettings}>
          {t("deviceUi.deviceSettings")}
          <ArrowUpRight className="size-3" />
        </Button>
        {props.activeProjectGrantCount > 0 ? (
          <Button
            variant="ghost"
            size="xs"
            disabled={!props.canConfigure || props.configuringAgentAccess}
            onClick={props.onRevokeAllGrants}
          >
            {t("deviceUi.revokeGrants")}
          </Button>
        ) : null}
        <Switch
          className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2"
          checked={props.effectiveAgentAccess}
          disabled={!props.canConfigure || props.configuringAgentAccess}
          aria-label={t("deviceUi.agentAccess")}
          onCheckedChange={props.onToggleAgentAccess}
        />
      </div>
    </div>
  );
}
