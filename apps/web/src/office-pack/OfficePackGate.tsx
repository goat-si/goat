import "~/i18n/groups/office";
import { useSyncExternalStore, type ReactNode } from "react";
import { FileSurfaceLoading, FileSurfaceNotice } from "~/components/files/fileSurfaceChrome";
import { Button } from "~/components/ui/button";
import { formatBytes } from "~/lib/formatBytes";
import { useWebT } from "~/timeline/webI18n";
import type { OfficePackBlobs } from "./officePackFiles.ts";
import type { OfficePackSession } from "./officePackSession.ts";
import type { OfficePackFailureCode } from "./officePackStore.ts";

const ERROR_KEYS = {
  "office-pack-offline": "office.pack.error.offline",
  "office-pack-unavailable": "office.pack.error.unavailable",
  "office-pack-interrupted": "office.pack.error.interrupted",
  "office-pack-damaged": "office.pack.error.damaged",
} as const satisfies Record<OfficePackFailureCode, string>;

const PANEL = "flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center text-xs leading-relaxed";

/** Shows its children once the pack is here. Until then: what is downloading, how much, and a way to stop or try again. */
export function OfficePackGate(props: {
  readonly session: OfficePackSession;
  readonly children: (files: OfficePackBlobs) => ReactNode;
}) {
  const t = useWebT();
  const { session } = props;
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);

  if (snapshot.status === "ready") {
    return (
      <>
        {snapshot.saved ? null : <FileSurfaceNotice>{t("office.pack.notSaved")}</FileSurfaceNotice>}
        {props.children(snapshot.files)}
      </>
    );
  }
  if (snapshot.status === "checking") return <FileSurfaceLoading />;
  if (snapshot.status === "downloading") {
    const percent = snapshot.totalBytes > 0 ? Math.floor((snapshot.receivedBytes / snapshot.totalBytes) * 100) : 0;
    const amount = t("office.pack.progress", {
      received: formatBytes(snapshot.receivedBytes),
      total: formatBytes(snapshot.totalBytes),
    });
    return (
      <div className={PANEL} data-office-pack="downloading">
        <p className="text-sm font-medium" role="status">
          {t("office.pack.downloading")}
        </p>
        <div
          role="progressbar"
          aria-label={t("office.pack.downloading")}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent}
          aria-valuetext={amount}
          className="h-1 w-56 max-w-full overflow-hidden rounded-full bg-muted"
        >
          <div className="h-full rounded-full bg-foreground" style={{ width: `${percent}%` }} />
        </div>
        <p className="tabular-nums text-muted-foreground">{amount}</p>
        <p className="max-w-sm text-muted-foreground">{t("office.pack.once")}</p>
        <Button type="button" variant="outline" size="sm" onClick={session.cancel}>
          {t("office.pack.cancel")}
        </Button>
      </div>
    );
  }
  return (
    <div className={PANEL} data-office-pack={snapshot.status} role={snapshot.status === "error" ? "alert" : "status"}>
      <p className="text-sm font-medium">{t(snapshot.status === "error" ? "office.pack.failed" : "office.pack.stopped")}</p>
      <p className="max-w-sm text-muted-foreground">
        {snapshot.status === "error" ? t(ERROR_KEYS[snapshot.code]) : t("office.pack.needed")}
      </p>
      <Button type="button" variant="outline" size="sm" onClick={session.retry}>
        {t(snapshot.status === "error" ? "office.pack.retry" : "office.pack.download")}
      </Button>
    </div>
  );
}
