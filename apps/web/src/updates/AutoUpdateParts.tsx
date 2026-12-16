// Automatic updates in the Update dialog: this machine's two switches, and each machine's last result.
import { useEffect } from "react";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import type { FleetAutoUpdateState } from "../host/fleetUpdateRpc.ts";
import { getWebLocale, useWebT } from "../i18n/index.ts";
import { Switch } from "../components/ui/switch";
import { cn } from "../lib/utils";
import { useHostGeneralSettings } from "../generalSettingsHost.ts";

function clock(iso: string | undefined): string | null {
  if (!iso) return null;
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return null;
  // In the language GOAT shows, as the rest of the update copy (the browser's own language may differ).
  return at.toLocaleTimeString(getWebLocale(), { hour: "2-digit", minute: "2-digit" });
}

/** One line under a machine's name: what its automatic updates did last. */
export function AutoUpdateLine({ state }: { readonly state: FleetAutoUpdateState }) {
  const t = useWebT();
  const at = clock(state.at);
  const next = clock(state.nextAttemptAt);
  const detail = state.detail ?? "";
  const text = (() => {
    switch (state.outcome) {
      case "off":
        return detail || t("fleetUpdates.auto.off");
      case "up_to_date":
        return t("fleetUpdates.auto.upToDate");
      case "waiting":
        return next ? t("fleetUpdates.auto.waitingUntil", { detail, time: next }) : detail;
      case "updating":
        return t("fleetUpdates.auto.updating", { detail });
      case "updated":
        return at ? t("fleetUpdates.auto.updatedAt", { detail, time: at }) : t("fleetUpdates.auto.updated", { detail });
      case "failed":
        return next ? t("fleetUpdates.auto.failedRetry", { detail, time: next }) : t("fleetUpdates.auto.failed", { detail });
    }
  })();
  return (
    <>
      <p
        data-fleet-auto-update={state.outcome}
        className={cn(
          "mt-0.5 text-xs",
          state.outcome === "failed" ? "text-warning-foreground" : "text-muted-foreground",
        )}
      >
        {text}
      </p>
      {state.needsPerson ? (
        <p data-fleet-auto-update-needs-person="" className="mt-0.5 text-xs text-muted-foreground">
          {t("fleetUpdates.auto.needsPerson", { detail: state.needsPerson })}
        </p>
      ) : null}
    </>
  );
}

/** This machine's switches; a Child that follows its Home shows the runtime switch read-only. The
 * server switch is always this machine's own: the host never ties its server to the Home. */
export function AutoUpdateSwitches({ local }: { readonly local: FleetAutoUpdateState | null }) {
  const t = useWebT();
  const host = useHostGeneralSettings({ localOnly: true });
  const follows = local?.followsHome;
  const live = host.status === "live";
  // On the desktop app the same switch also governs the app's own updater: off pauses its
  // installs, on lets it restart into an update once work is idle (its "restart when idle").
  const desktop = useDesktopUpdates();
  const app = desktop.state !== null && desktop.state.enabled ? desktop.state : null;
  const runtimes = follows ? local?.runtimes ?? true : host.settings.automaticRuntimeUpdates ?? true;
  const hostServers = host.settings.automaticServerUpdates ?? true;
  const servers = hostServers && (app === null || app.installPolicy !== "paused");
  const setServers = (checked: boolean) => {
    void host.save("automaticServerUpdates", { automaticServerUpdates: checked });
    if (app !== null) void desktop.setInstallPolicy(checked ? "restart-when-idle" : "paused");
  };
  const error = host.errors.automaticRuntimeUpdates ?? host.errors.automaticServerUpdates;
  return (
    <div
      data-fleet-auto-update-settings=""
      className="flex flex-col gap-1.5 rounded-lg border border-border/75 bg-muted/25 px-3 py-2"
    >
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5">
        <span className="text-xs font-medium text-foreground">{t("fleetUpdates.auto.title")}</span>
        <div className="flex items-center gap-4">
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            <Switch
              size="sm"
              data-fleet-auto-runtimes=""
              aria-label={t("fleetUpdates.auto.runtimesAria")}
              checked={runtimes}
              disabled={Boolean(follows) || !live || host.saving.automaticRuntimeUpdates}
              onCheckedChange={(checked) =>
                void host.save("automaticRuntimeUpdates", { automaticRuntimeUpdates: Boolean(checked) })}
            />
            <span>{t("fleetUpdates.auto.runtimes")}</span>
          </label>
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            <Switch
              size="sm"
              data-fleet-auto-servers=""
              aria-label={t(app !== null ? "fleetUpdates.auto.appAndServerAria" : "fleetUpdates.auto.serversAria")}
              checked={servers}
              disabled={!live || host.saving.automaticServerUpdates}
              onCheckedChange={(checked) => setServers(Boolean(checked))}
            />
            <span>{t(app !== null ? "fleetUpdates.auto.appAndServer" : "fleetUpdates.auto.servers")}</span>
          </label>
        </div>
      </div>
      <p className="text-xs text-muted-foreground">
        {follows ? t("fleetUpdates.auto.followsHome", { home: follows }) : t("fleetUpdates.auto.help")}
      </p>
      {error ? (
        <p role="alert" className="text-xs text-error-foreground">
          {error}
        </p>
      ) : null}
    </div>
  );
}

/**
 * Keeps the desktop app's own updater under the host's automatic-update switch wherever it was
 * changed (this dialog, `goat2 settings`, another client): while the switch is off the app's
 * installs stay paused. Turning it on leaves the person's install choice (About) as it is.
 * Mounted once, in the rail's update trigger.
 */
export function AutoUpdateDesktopSync() {
  const host = useHostGeneralSettings({ localOnly: true });
  const desktop = useDesktopUpdates();
  const off = host.status === "live" && host.settings.automaticServerUpdates === false;
  const app = desktop.state !== null && desktop.state.enabled ? desktop.state : null;
  const needsPause = off && app !== null && app.installPolicy !== "paused";
  const { setInstallPolicy } = desktop;
  // ratchet-allow react-effect-hooks -- Synchronize the external desktop updater's install policy with the host setting.
  useEffect(() => {
    if (needsPause) void setInstallPolicy("paused");
  }, [needsPause, setInstallPolicy]);
  return null;
}
