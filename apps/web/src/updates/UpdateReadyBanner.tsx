import { useState, useSyncExternalStore } from "react";
import { useDesktopUpdates, type DesktopUpdatesStore, type UseDesktopUpdatesResult } from "../desktop/desktopUpdates.ts";
import { useWebT } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { updateReadySnooze } from "./updateReadySnooze.ts";

export function UpdateReadyBanner({ store, nowMs = Date.now }: { readonly store?: DesktopUpdatesStore | undefined; readonly nowMs?: () => number }) {
  const desktop = useDesktopUpdates(store);
  const snooze = useSyncExternalStore(updateReadySnooze.subscribe, updateReadySnooze.getSnapshot, updateReadySnooze.getSnapshot);
  const state = desktop.state;
  const version = state?.stagedVersion ?? state?.downloadedVersion ?? state?.availableVersion;
  if (snooze === undefined || !state || !version || (state.status !== "ready" && state.status !== "downloaded") || state.errorContext === "install" || state.notAppliedVersion || state.lastInstallFailure || state.pendingRestartReason !== null || state.installPolicy === "paused" || (snooze?.version === version && snooze.untilMs > nowMs())) return null;
  return <ReadyContent key={version} version={version} desktop={desktop} nowMs={nowMs} />;
}

function ReadyContent({ version, desktop, nowMs }: { readonly version: string; readonly desktop: UseDesktopUpdatesResult; readonly nowMs: () => number }) {
  const t = useWebT();
  const [mountedAt] = useState(nowMs);
  // A row of its own below the title bar, like the lost connection and the full disk: it moves neither the window buttons
  // nor the header, and lies over no control of the page.
  return (
    <div className="flex shrink-0 justify-center px-4 py-1.5">
      <div
        role="status"
        aria-live="polite"
        data-update-ready-banner=""
        className="flex min-w-0 flex-wrap items-center justify-end gap-2 rounded-xl border border-border bg-popover py-1.5 pr-1.5 pl-3 text-sm text-popover-foreground shadow-md"
      >
        <span className="min-w-0 flex-1">{desktop.state?.installPolicy === "install-on-quit" ? t("desktop.readySnooze.quit", { version }) : t("desktop.readySnooze.idle", { version })}</span>
        <Button type="button" size="sm" variant="ghost" onClick={() => { void updateReadySnooze.snooze(version); }}>{t("desktop.readySnooze.later")}</Button>
        <Button type="button" size="sm" data-update-ready-restart="" onClick={() => { if (nowMs() - mountedAt >= 500) void desktop.installUpdate(); }}>{t("desktop.readySnooze.restart")}</Button>
      </div>
    </div>
  );
}
