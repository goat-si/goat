// The Inbox sidebar's loading rows. They are in the entry bundle, because they also hold the sidebar while the Inbox's own
// code is on its way (surfaces.shell.ts): keep this file free of inbox state.
import { useWebT } from "../i18n/index.ts";
import "../motion/microMotion.css";

/** The rows that stand in for the waiting requests until the host has answered. */
export function InboxRowsLoading() {
  const t = useWebT();
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t("inbox.loadingAria")}
      data-inbox-loading=""
      className="flex flex-col"
    >
      <span className="sr-only">{t("inbox.loadingSr")}</span>
      <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-0.5">
        {[0, 1, 2].map((row) => (
          <div
            key={row}
            className="flex h-[57px] flex-col justify-center gap-2 px-2.5"
          >
            <div className="flex items-center justify-between gap-2">
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3.5 w-32" />
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-10" />
            </div>
            <div className="flex items-center gap-1.5">
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-14 shrink-0" />
              <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-3 w-28 max-w-full" />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

/** The sidebar while its code loads: the rows stand where the loaded sidebar draws them, below its search and filters. */
export function InboxSidebarPending() {
  return <div data-inbox-sidebar-pending="" style={{ paddingTop: 100 }}><InboxRowsLoading /></div>;
}
