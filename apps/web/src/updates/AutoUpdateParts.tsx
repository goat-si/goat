// Automatic updates in the Update dialog: this machine's two switches, and each machine's last result.
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import type { FleetAutoUpdateState } from "../host/fleetUpdateRpc.ts";
import { getWebLocale, useWebT } from "../i18n/index.ts";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select";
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

type UpdateWindow = { readonly startMinute: number; readonly endMinute: number };
const WAIT = "wait";
const windowKey = (window: UpdateWindow) => window.startMinute + "-" + window.endMinute;
const HOURS: readonly UpdateWindow[] = Array.from({ length: 24 }, (_, hour) => ({ startMinute: hour * 60, endMinute: ((hour + 1) % 24) * 60 }));
// A plain date: this names a time on that machine's clock, whatever this browser's own time zone does.
const timeOfDay = (minute: number) =>
  new Date(Date.UTC(2000, 0, 1, 0, minute)).toLocaleTimeString(getWebLocale(), { hour: "2-digit", minute: "2-digit", timeZone: "UTC" });

/** What updates do while threads run: wait for them, the default, or stop them at a time the person chose (#7237). */
function UpdateWindowSelect({ window, disabled, onChange }: {
  readonly window: UpdateWindow | null; readonly disabled: boolean; readonly onChange: (window: UpdateWindow | null) => void;
}) {
  const t = useWebT();
  // One set elsewhere (the settings file) need not be a full hour.
  const choices = window && !HOURS.some((hour) => windowKey(hour) === windowKey(window)) ? [window, ...HOURS] : HOURS;
  const items = [
    { value: WAIT, label: t("fleetUpdates.auto.windowWait") },
    ...choices.map((choice) => ({
      value: windowKey(choice),
      label: t("fleetUpdates.auto.windowAt", { start: timeOfDay(choice.startMinute), end: timeOfDay(choice.endMinute) }),
    })),
  ];
  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1.5">
        <span className="text-xs text-muted-foreground">{t("fleetUpdates.auto.window")}</span>
        <Select
          items={items} value={window ? windowKey(window) : WAIT} disabled={disabled}
          onValueChange={(value) => onChange(choices.find((choice) => windowKey(choice) === value) ?? null)}
        >
          <SelectTrigger size="sm" className="w-auto min-w-56" data-fleet-auto-window="" aria-label={t("fleetUpdates.auto.window")}>
            <SelectValue />
          </SelectTrigger>
          <SelectPopup alignItemWithTrigger={false} align="end" className="max-h-72">
            {items.map((item) => <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>)}
          </SelectPopup>
        </Select>
      </div>
      {window ? <p data-fleet-auto-window-hint="" className="text-xs text-muted-foreground">{t("fleetUpdates.auto.windowHint")}</p> : null}
    </div>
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
  // installs, on downloads in the background for the next quit.
  const desktop = useDesktopUpdates();
  const app = desktop.state !== null && desktop.state.enabled ? desktop.state : null;
  const runtimes = follows ? local?.runtimes ?? true : host.settings.automaticRuntimeUpdates ?? true;
  const hostServers = host.settings.automaticServerUpdates ?? true;
  const servers = hostServers && (app === null || app.installPolicy !== "paused");
  const setServers = (checked: boolean) => {
    void host.save("automaticServerUpdates", { automaticServerUpdates: checked });
    if (app !== null) void desktop.setInstallPolicy(checked ? "install-on-quit" : "paused");
  };
  const error = host.errors.automaticRuntimeUpdates ?? host.errors.automaticServerUpdates ?? host.errors.automaticUpdateWindow;
  return (
    <div
      data-fleet-auto-update-settings=""
      className="flex flex-col gap-1.5 border-t border-border/65 pt-3"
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
      <UpdateWindowSelect
        window={host.settings.automaticUpdateWindow ?? null}
        disabled={!live || (!runtimes && !servers) || host.saving.automaticUpdateWindow === true}
        onChange={(automaticUpdateWindow) => void host.save("automaticUpdateWindow", { automaticUpdateWindow })}
      />
      {follows ? <p className="text-xs text-muted-foreground">{t("fleetUpdates.auto.followsHome", { home: follows })}</p> : null}
      {error ? (
        <p role="alert" className="text-xs text-error-foreground">
          {error}
        </p>
      ) : null}
    </div>
  );
}
