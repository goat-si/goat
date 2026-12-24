// The running goat2-host is older than this app ships: after an app-only update, or while its replacement waits for running
// work. Says which versions, what it waits for, and restarts it on request, so nobody stays on an old host unaware.
import { Fragment, useState } from "react";
import type { UseDesktopUpdatesResult } from "../desktop/desktopUpdates.ts";
import { useWebT } from "../i18n/index.ts";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { Button } from "../components/ui/button";
import { Spinner } from "../components/ui/spinner";

/** Running tasks the restart would stop; null while unknown. */
type Confirm = { readonly busy: number | null };

export function HostCoreNotice({ desktop }: { readonly desktop: Pick<UseDesktopUpdatesResult, "state" | "restartHostCore"> }) {
  const t = useWebT();
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [restarting, setRestarting] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const hostCore = desktop.state?.hostCore ?? null;
  if (hostCore === null) return null;

  const busy = hostCore.busyThreads;
  const versions = t("desktop.updates.hostCoreVersions", { running: hostCore.runningVersion, shipped: hostCore.shippedVersion });
  const waits = !hostCore.replaceQueued
    ? t("desktop.updates.hostCoreNotQueued")
    : busy === null || busy === 0
      ? t("desktop.updates.hostCoreQueued")
      : busy === 1
        ? t("desktop.updates.hostCoreQueuedOne")
        : t("desktop.updates.hostCoreQueuedOther", { count: busy });

  const restart = async (force: boolean) => {
    setConfirm(null);
    setRefused(null);
    setRestarting(true);
    const result = await desktop.restartHostCore(force);
    setRestarting(false);
    // Work that began after the last count: the host was not touched, so ask.
    if (result?.kind === "busy") setConfirm({ busy: result.busyThreads });
    else if (result?.kind === "refused") setRefused(result.reason);
  };
  const stops = confirm?.busy ?? null;

  return (
    <section
      data-host-core-notice=""
      className="rounded-lg border border-warning/40 bg-warning-surface px-3 py-2.5 text-xs text-foreground"
    >
      <div className="flex items-center justify-between gap-3">
        <h3 className="text-sm font-medium text-warning-foreground">{t("desktop.updates.hostCoreTitle")}</h3>
        <Button
          type="button"
          size="xs"
          variant="outline"
          className="shrink-0 gap-1.5"
          data-host-core-restart=""
          aria-busy={restarting || undefined}
          disabled={restarting}
          onClick={() => (busy === 0 ? void restart(false) : setConfirm({ busy }))}
        >
          {restarting ? <Spinner size="xs" tone="current" /> : null}
          <span>{t(restarting ? "desktop.updates.hostCoreRestarting" : "desktop.updates.hostCoreRestart")}</span>
        </Button>
      </div>
      <div role="status">
        {/* Each version stays on one line; the line wraps only at the spaces between them. */}
        <p data-host-core-versions="" className="mt-1 tabular-nums">
          {versions.split(" ").map((part, index) => (
            <Fragment key={index}>
              {index > 0 ? " " : null}
              <span className="whitespace-nowrap">{part}</span>
            </Fragment>
          ))}
        </p>
        <p data-host-core-waits="" className="mt-0.5">{waits}</p>
      </div>
      {refused !== null ? (
        <p role="alert" data-host-core-refused="" className="mt-1 text-error-foreground [overflow-wrap:anywhere]">
          {t("desktop.updates.hostCoreFailed", { reason: refused })}
        </p>
      ) : null}
      <AlertDialog open={confirm !== null} onOpenChange={(open) => (open ? undefined : setConfirm(null))}>
        <AlertDialogPopup data-host-core-confirm="" className="max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle className="text-base">{t("desktop.updates.hostCoreConfirmTitle")}</AlertDialogTitle>
            <AlertDialogDescription className="text-sm">
              {stops === null
                ? t("desktop.updates.hostCoreConfirmUnknown")
                : stops === 1
                  ? t("desktop.updates.hostCoreConfirmOne")
                  : t("desktop.updates.hostCoreConfirmOther", { count: stops })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button type="button" size="sm" variant="outline" data-slot="dialog-action" data-host-core-confirm-cancel="" onClick={() => setConfirm(null)}>
              {t("fleetUpdates.dialog.cancel")}
            </Button>
            <Button type="button" size="sm" variant="destructive" data-host-core-confirm-restart="" onClick={() => void restart(true)}>
              {t("desktop.updates.hostCoreConfirmAction")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogPopup>
      </AlertDialog>
    </section>
  );
}
