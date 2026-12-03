import { msg, useGT, useLocale, useMessages } from "gt-react";
import {
  resolveEnvironmentMachineKind,
  type EnvironmentId,
  type RemoteLaunch,
  type DesktopSshPreparationProgress,
  type ThreadId,
} from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  presentRemoteLaunches,
  type RemoteLaunchHostGroup,
} from "@goat/client-runtime/state/remote-launches";
import { useAtomValue } from "@effect/atom-react";
import { useNavigate } from "@tanstack/react-router";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { useEffect, useRef, useState } from "react";
import * as Effect from "effect/Effect";
import { sshRuntimePhaseText } from "@goat/client-runtime/state/sshRuntime";
import { isSshConnectionSuperseded } from "./ConnectionsSettings.logic";

import { connectSshEnvironment as connectSshEnvironmentAtom } from "~/connection/onboarding";
import { desktopOwnsSshHostConfig } from "~/connection/platform";
import { useThreadShells } from "~/state/entities";
import {
  type EnvironmentPresentation,
  useEnvironments,
  usePrimaryEnvironment,
} from "~/state/environments";
import { environmentPresentations } from "~/state/presentation";
import { serverEnvironment } from "~/state/server";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import { useAtomCommand } from "~/state/use-atom-command";
import { buildThreadRouteParams } from "~/threadRoutes";
import { formatElapsedDurationLabel } from "~/timestampFormat";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { EnvironmentRow } from "./EnvironmentRow";
import { FoldedSettingsSection } from "./FoldedSettingsSection";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting";

const STATE_LABELS: Record<NonNullable<RemoteLaunch["state"]>, string> = {
  launching: msg("Launching"),
  running: msg("Running"),
  idle: msg("Idle"),
  settled: msg("Done"),
  cancelled: msg("Cancelled"),
  lost: msg("Outcome unknown"),
};

const errorMessage = (error: unknown) =>
  error instanceof Error && error.message.trim().length > 0 ? error.message : String(error);

function launchStatus(
  launch: RemoteLaunch,
  gt: ReturnType<typeof useGT>,
  m: ReturnType<typeof useMessages>,
  locale: string,
): string {
  if (launch.dismissedAt != null) return gt("Dismissed");
  if (launch.hostUnavailableSince !== null) {
    const away = formatElapsedDurationLabel(launch.hostUnavailableSince, Date.now(), locale);
    const host =
      away === "" || away === "just now"
        ? gt("Host unreachable")
        : gt("Host unreachable for {duration}", { duration: away });
    return launch.state === "lost" ? `${host} · ${gt("Outcome unknown")}` : host;
  }
  return launch.state === null ? gt("Watched") : m(STATE_LABELS[launch.state]);
}

/** Each connected environment's remote launches, for the environments that have any. */
const remoteLaunchesAtom = Atom.make((get) => {
  const listed: Array<{
    readonly environmentId: EnvironmentId;
    readonly launches: ReadonlyArray<RemoteLaunch>;
    readonly truncated: boolean;
  }> = [];
  for (const [environmentId, presentation] of get(environmentPresentations.presentationsAtom)) {
    if (presentation.connection.phase !== "connected") continue;
    const result = Option.getOrNull(
      AsyncResult.value(get(serverEnvironment.remoteLaunches({ environmentId, input: {} }))),
    );
    if (result !== null && result.launches.length > 0) listed.push({ environmentId, ...result });
  }
  return listed;
}).pipe(Atom.withLabel("web:settings:remote-launches"));

/**
 * Threads that connected environments launched on other machines over SSH.
 * A thread opens here when this client is connected to its machine too; on
 * desktop the machine can be added over SSH with the dispatcher's host alias.
 */
export function RemoteLaunchesSettings() {
  const gt = useGT();
  const { environments } = useEnvironments();
  const listed = useAtomValue(remoteLaunchesAtom);
  const shells = useThreadShells();
  const setting = useTranslatedSearchableSetting();
  const dispatchers = listed.flatMap((entry) => {
    const dispatcher = environments.find(
      (environment) => environment.environmentId === entry.environmentId,
    );
    if (dispatcher === undefined) return [];
    return [
      {
        dispatcher,
        truncated: entry.truncated,
        count: entry.launches.length,
        groups: presentRemoteLaunches({
          dispatcherEnvironmentId: entry.environmentId,
          launches: entry.launches,
          shells,
        }),
      },
    ];
  });
  if (dispatchers.length === 0) return null;
  const total = dispatchers.reduce((sum, entry) => sum + entry.count, 0);
  const { id, title } = setting("remote-launches");
  return (
    <FoldedSettingsSection
      id={id}
      title={title}
      summary={gt("{count, plural, one {# thread} other {# threads}} on other machines", {
        count: total,
      })}
    >
      <p className="px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
        {gt(
          "Threads your environments started over SSH. Open one when this app is also connected to its machine.",
        )}
      </p>
      {dispatchers.map(({ dispatcher, groups, truncated, count }) => (
        <div key={dispatcher.environmentId} className="border-t border-border/50">
          {dispatchers.length > 1 ? (
            <p className="px-3 pt-3 pb-1 text-xs font-medium text-muted-foreground sm:px-4">
              {gt("From {name}", { name: dispatcher.label })}
            </p>
          ) : null}
          {groups.map((group) => (
            <RemoteHostLaunches
              key={group.host}
              dispatcher={dispatcher}
              group={group}
              hostEnvironment={
                environments.find(
                  (environment) => environment.environmentId === group.environmentId,
                ) ?? null
              }
              shells={shells}
            />
          ))}
          {truncated ? (
            <p className="px-3 pb-2.5 text-xs text-muted-foreground sm:px-4">
              {gt("Showing the most recent {count}.", { count })}
            </p>
          ) : null}
        </div>
      ))}
    </FoldedSettingsSection>
  );
}

function RemoteHostLaunches({
  dispatcher,
  group,
  hostEnvironment,
  shells,
}: {
  readonly dispatcher: EnvironmentPresentation;
  readonly group: RemoteLaunchHostGroup;
  readonly hostEnvironment: EnvironmentPresentation | null;
  readonly shells: ReturnType<typeof useThreadShells>;
}) {
  const gt = useGT();
  const m = useMessages();
  const locale = useLocale();
  const navigate = useNavigate();
  const connectSshEnvironment = useAtomCommand(connectSshEnvironmentAtom, {
    reportFailure: false,
  });
  const [connecting, setConnecting] = useState(false);
  const [preparation, setPreparation] = useState<DesktopSshPreparationProgress | null>(null);
  const submission = useRef(0);
  useEffect(
    () => () => {
      submission.current += 1;
    },
    [],
  );
  const preflightSshHost = useAtomCommand(serverEnvironment.preflightSshHost, {
    reportFailure: false,
  });
  // The desktop dials through its own server's SSH config, so that server checks the host too.
  const primary = usePrimaryEnvironment();
  const own = primary?.environmentId ?? null;
  const primaryHttpBaseUrl =
    primary?.entry.target._tag === "PrimaryConnectionTarget"
      ? primary.entry.target.httpBaseUrl
      : null;
  const checkedBy =
    own === null || own === dispatcher.environmentId
      ? [dispatcher.environmentId]
      : [own, dispatcher.environmentId];
  const canCheckDispatcher = useAtomValue(
    serverEnvironment.preflightSshHost.permissionAtom(dispatcher.environmentId),
  );
  const canCheckOwn = useAtomValue(
    serverEnvironment.preflightSshHost.permissionAtom(own ?? dispatcher.environmentId),
  );
  // As Add device: only with this desktop's native primary, whose SSH config the own check reads and
  // the desktop dials with, and only where a person may run both guarded SSH checks.
  const canConnectOverSsh =
    own !== null &&
    desktopOwnsSshHostConfig(window.desktopBridge, primaryHttpBaseUrl) &&
    canCheckDispatcher &&
    canCheckOwn;
  const dismissLaunch = useAtomCommand(serverEnvironment.dismissRemoteLaunch, {
    reportFailure: false,
  });
  const canDismiss = useAtomValue(
    serverEnvironment.dismissRemoteLaunch.permissionAtom(dispatcher.environmentId),
  );
  const [dismissing, setDismissing] = useState<ThreadId | null>(null);
  const dismiss = async (threadId: ThreadId) => {
    setDismissing(threadId);
    const result = await dismissLaunch({
      environmentId: dispatcher.environmentId,
      input: { host: group.host, threadId },
    });
    setDismissing(null);
    if (result._tag === "Failure")
      toastManager.add({
        type: "error",
        title: gt("Could not dismiss this launch"),
        description: errorMessage(squashAtomCommandFailure(result)),
      });
    else if (result.value.dispatches + result.value.watches === 0)
      toastManager.add({
        type: "info",
        title: gt("{host} answered again", { host: group.host }),
        description: gt("GOAT is following this thread again, so there is nothing to dismiss."),
      });
  };
  const connectHost = async () => {
    if (connecting) return;
    const submissionId = ++submission.current;
    setConnecting(true);
    const connect = async () => {
      // Each guarded SSH check (this desktop's own server and the GOAT that launched there) refuses
      // a disposable machine under any alias: its Pen alias (Pen's pen-<name> too) offline, or the
      // ED25519 key it offers. Nothing connects after a failed step.
      for (const environmentId of checkedBy) {
        const checked = await preflightSshHost({ environmentId, input: { host: group.host } });
        if (submission.current !== submissionId) return;
        if (checked._tag === "Failure") {
          if (!isAtomCommandInterrupted(checked))
            toastManager.add({
              type: "error",
              title: gt("Could not connect {host}", { host: group.host }),
              description: errorMessage(squashAtomCommandFailure(checked)),
            });
          return;
        }
        const failed = checked.value.steps.find((step) => step.state === "failed");
        if (failed !== undefined) {
          toastManager.add({
            type: "error",
            title: gt("Could not connect {host}", { host: group.host }),
            description: failed.detail ?? failed.summary,
          });
          return;
        }
      }
      const result = await connectSshEnvironment({
        target: { alias: group.host, hostname: group.host, username: null, port: null },
        label: "",
        onPreparationProgress: (progress) =>
          Effect.sync(() => {
            if (submission.current === submissionId)
              setPreparation(progress.phase === null ? null : progress);
          }),
      });
      if (submission.current !== submissionId) return;
      if (result._tag === "Failure") {
        if (
          !isAtomCommandInterrupted(result) &&
          !isSshConnectionSuperseded(squashAtomCommandFailure(result))
        ) {
          toastManager.add({
            type: "error",
            title: gt("Could not connect {host}", { host: group.host }),
            description: errorMessage(squashAtomCommandFailure(result)),
          });
        }
        return;
      }
      toastManager.add({
        type: "success",
        title: gt("{host} connected", { host: group.host }),
        description: gt("Its threads open from here once they load."),
      });
    };
    await connect()
      .catch((error: unknown) => {
        if (submission.current !== submissionId || isSshConnectionSuperseded(error)) return;
        toastManager.add({
          type: "error",
          title: gt("Could not connect {host}", { host: group.host }),
          description: errorMessage(error),
        });
      })
      .finally(() => {
        if (submission.current !== submissionId) return;
        submission.current += 1;
        setPreparation(null);
        setConnecting(false);
      });
  };
  return (
    <>
      <EnvironmentRow
        kind={resolveEnvironmentMachineKind(hostEnvironment?.serverConfig ?? null)}
        label={group.host}
        subtitle={
          preparation?.phase
            ? m(sshRuntimePhaseText(preparation.phase))
            : hostEnvironment !== null
              ? gt("Connected as {name}", { name: hostEnvironment.label })
              : canConnectOverSsh
                ? gt("Not connected to this app. Connect over SSH as {host}.", { host: group.host })
                : gt(
                    "Not connected to this app. Pair {host} under Environments to open these threads.",
                    { host: group.host },
                  )
        }
      >
        {hostEnvironment === null && canConnectOverSsh ? (
          <Button
            size="xs"
            variant="outline"
            disabled={connecting}
            onClick={() => void connectHost()}
          >
            {connecting ? gt("Connecting…") : gt("Connect")}
          </Button>
        ) : null}
      </EnvironmentRow>
      <ul className="pb-1.5">
        {group.launches.map((entry, index) => {
          const launcherTitle =
            shells.find(
              (shell) =>
                shell.environmentId === dispatcher.environmentId &&
                shell.id === entry.launch.launcherThreadId,
            )?.title ?? null;
          const ref = entry.ref;
          return (
            <li
              key={entry.launch.threadId ?? `pending-${index}`}
              className="flex items-center gap-2 py-1.5 pr-3 pl-10 sm:pr-4 sm:pl-11"
            >
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm">
                  {entry.title ??
                    (entry.launch.threadId === null ? gt("Not started") : gt("Untitled"))}
                </p>
                <p className="truncate text-xs text-muted-foreground">
                  {[
                    launchStatus(entry.launch, gt, m, locale),
                    launcherTitle === null
                      ? null
                      : gt("Launched by {name}", { name: launcherTitle }),
                    entry.launch.latest?.summary ?? null,
                  ]
                    .filter((part): part is string => part !== null)
                    .join(" · ")}
                </p>
              </div>
              {launcherTitle !== null ? (
                <Button
                  size="xs"
                  variant="ghost-muted"
                  onClick={() =>
                    void navigate({
                      to: "/$environmentId/$threadId",
                      params: buildThreadRouteParams(
                        scopeThreadRef(dispatcher.environmentId, entry.launch.launcherThreadId),
                      ),
                    })
                  }
                >
                  {gt("Launcher")}
                </Button>
              ) : null}
              {canDismiss && entry.launch.dismissable === true && entry.launch.threadId !== null ? (
                <Button
                  size="xs"
                  variant="ghost-muted"
                  disabled={dismissing !== null}
                  onClick={() => {
                    const threadId = entry.launch.threadId;
                    if (threadId !== null) void dismiss(threadId);
                  }}
                >
                  {dismissing === entry.launch.threadId ? gt("Dismissing…") : gt("Dismiss")}
                </Button>
              ) : null}
              <Button
                size="xs"
                variant="outline"
                disabled={ref === null}
                onClick={() => {
                  if (ref === null) return;
                  void navigate({
                    to: "/$environmentId/$threadId",
                    params: buildThreadRouteParams(ref),
                  });
                }}
              >
                {gt("Open")}
              </Button>
            </li>
          );
        })}
      </ul>
    </>
  );
}
