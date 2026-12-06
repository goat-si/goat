// OpenCodex model sync strip and feedback renderer for the Runtimes tab of UpdateEverythingDialog.
import type { OpenCodexSyncResult } from "../../../../host/fleetUpdateRpc.ts";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { Button } from "../../../components/ui/button";
import { Spinner } from "../../../components/ui/spinner";

export type OpenCodexSyncState =
  | { readonly status: "idle" }
  | { readonly status: "syncing" }
  | { readonly status: "succeeded"; readonly result: OpenCodexSyncResult }
  | { readonly status: "failed"; readonly message: string };

const DEFERRED_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  busy: "fleetUpdates.dialog.syncDeferredBusy",
  activity_unknown: "fleetUpdates.dialog.syncDeferredActivityUnknown",
  no_link: "fleetUpdates.dialog.syncDeferredNoLink",
  not_fenced: "fleetUpdates.dialog.syncDeferredNotFenced",
  child_too_old: "fleetUpdates.dialog.syncDeferredChildTooOld",
  opencodex_too_old: "fleetUpdates.dialog.syncDeferredOpencodexTooOld",
};

function OpenCodexSyncFeedback({ syncState }: { readonly syncState: OpenCodexSyncState }) {
  const t = useWebT();
  if (syncState.status === "idle" || syncState.status === "syncing") return null;
  if (syncState.status === "failed") {
    return (
      <p data-opencodex-sync-status="failed" role="alert" className="mt-1 text-xs text-error-foreground">
        {syncState.message}
      </p>
    );
  }
  const { syncedHosts, failedHosts, deferredHosts, unknownHosts, modelsLoaded } = syncState.result;
  // Children not synced this time (P1-03.1): each one says why, and an unknown outcome says the sync may have run.
  const deferredReason = (reason: string): string => {
    const key = DEFERRED_KEYS[reason];
    return key ? t(key) : t("fleetUpdates.dialog.syncDeferredOther", { reason });
  };
  const notSynced =
    failedHosts.length + deferredHosts.length + unknownHosts.length > 0 ? (
      <ul data-opencodex-sync-not-synced="" className="mt-1 list-none space-y-0.5 text-xs text-warning-foreground">
        {failedHosts.map((entry) => (
          <li key={"failed:" + entry.host} data-opencodex-sync-failed={entry.linkMismatch ?? "error"}>
            {entry.error
              ? t("fleetUpdates.dialog.syncDeferred", { host: entry.host, why: entry.error })
              : entry.host}
          </li>
        ))}
        {deferredHosts.map((entry) => (
          <li key={"deferred:" + entry.host} data-opencodex-sync-deferred={entry.reason}>
            {t("fleetUpdates.dialog.syncDeferred", {
              host: entry.host,
              why: deferredReason(entry.reason),
            })}
          </li>
        ))}
        {unknownHosts.map((entry) => (
          <li key={"unknown:" + entry.host} data-opencodex-sync-unknown={entry.cause}>
            {t("fleetUpdates.dialog.syncUnknown", { host: entry.host })}
          </li>
        ))}
      </ul>
    ) : null;
  if (failedHosts.length > 0) {
    const partialMessage =
      failedHosts.length === 1
        ? t("fleetUpdates.dialog.syncPartialFailureOne", {
            models: modelsLoaded,
            failed: failedHosts.length,
          })
        : t("fleetUpdates.dialog.syncPartialFailureOther", {
            models: modelsLoaded,
            failed: failedHosts.length,
          });
    return (
      <>
        <p data-opencodex-sync-status="partial" role="status" className="mt-1 text-xs text-warning-foreground">
          {partialMessage}
        </p>
        {notSynced}
      </>
    );
  }
  const hostCount = syncedHosts.length;
  const message =
    hostCount === 1
      ? t("fleetUpdates.dialog.syncSuccessOne", { models: modelsLoaded, hosts: hostCount })
      : t("fleetUpdates.dialog.syncSuccessOther", { models: modelsLoaded, hosts: hostCount });
  return (
    <>
      <p data-opencodex-sync-status="succeeded" role="status" className="mt-1 text-xs text-success-foreground">
        {message}
      </p>
      {notSynced}
    </>
  );
}

export function OpenCodexSyncStrip({
  syncState,
  disabled,
  onSync,
}: {
  readonly syncState: OpenCodexSyncState;
  readonly disabled: boolean;
  readonly onSync: () => void;
}) {
  const t = useWebT();
  return (
    <div
      data-opencodex-sync-strip=""
      className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/35 px-3 py-2.5"
    >
      <div className="min-w-0 flex-1">
        <p className="text-xs text-muted-foreground">
          {t("fleetUpdates.dialog.openCodexSyncHelper")}
        </p>
        <OpenCodexSyncFeedback syncState={syncState} />
      </div>
      <Button
        type="button"
        size="xs"
        variant="outline"
        disabled={syncState.status === "syncing" || disabled}
        onClick={onSync}
        data-opencodex-sync-btn=""
      >
        {syncState.status === "syncing" ? (
          <>
            <Spinner size="xs" tone="current" />
            <span>{t("fleetUpdates.dialog.syncingOpenCodex")}</span>
          </>
        ) : (
          t("fleetUpdates.dialog.syncOpenCodex")
        )}
      </Button>
    </div>
  );
}
