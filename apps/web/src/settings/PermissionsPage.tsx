// GOAT 1 CuaSetupDialog.logic.ts:113-122 and CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2.
// Notification permission handling: GOAT 1 NotificationSettings.tsx:49-76 @ 916b5ccc1b2.
// C5-44 identifies the app whose grants are reported; v1 passes a target to MacPermissions.ts:31-43 @ 916b5ccc1b2.
import { useEffect, useRef, useState } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import { resolvePermissionGuideTarget } from "../host/computerUseViewModel.ts";
import { useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import type { Goat2DesktopBridge } from "../env.d.ts";

export const SETTINGS_PERMISSIONS_PATH = "/settings/permissions";
type Pane = Parameters<NonNullable<Goat2DesktopBridge["openSystemSettings"]>>[0];
export type GuidePane = "accessibility" | "screen-recording";
const GUIDE_UNFOCUSED_POLL_MS = 5 * 60_000;

export interface ActiveGuideState {
  readonly pane: GuidePane;
  readonly openedAt: number;
}

export function isPaneGranted(perms: ComputerUsePermissions | null, pane: GuidePane): boolean {
  return pane === "accessibility" ? perms?.accessibility === "granted" : perms?.screenRecording === "granted";
}

export function isActiveGuideWatching(ref: { current: ActiveGuideState | null }): boolean {
  const active = ref.current;
  if (!active) return false;
  if (Date.now() - active.openedAt > GUIDE_UNFOCUSED_POLL_MS) {
    ref.current = null;
    return false;
  }
  return true;
}

export function closeActiveGuideIfGranted(
  ref: { current: ActiveGuideState | null },
  next: ComputerUsePermissions | null,
  onClosed?: (pane: GuidePane) => void,
): void {
  const active = ref.current;
  if (!active || !isPaneGranted(next, active.pane)) return;
  ref.current = null;
  onClosed?.(active.pane);
  void window.goat2Desktop?.closePermissionGuide?.().catch(() => {});
}

export const permissionsAvailable = () => typeof window !== "undefined" && window.goat2Desktop?.platform === "darwin";
export function grantLabel(value: ComputerUsePermissions["accessibility"] | undefined): string {
  return webT(
    value === "granted"
      ? "settings.permissions.grant.granted"
      : value === "missing"
        ? "settings.permissions.grant.missing"
        : "settings.permissions.grant.unknown",
  );
}
export function notificationLabel(value: NotificationPermission | undefined): string {
  return webT(
    value === "granted"
      ? "settings.permissions.notification.granted"
      : value === "denied"
        ? "settings.permissions.notification.denied"
        : value === "default"
          ? "settings.permissions.notification.default"
          : "settings.permissions.notification.unavailable",
  );
}

/** Timer and event listeners live only while the page is mounted. */
export function watchVisiblePermissions(
  refresh: () => void,
  win: Window,
  doc: Document,
  pollWhileUnfocused?: () => boolean,
): () => void {
  const check = () => {
    if (doc.visibilityState !== "hidden" && (doc.hasFocus() || pollWhileUnfocused?.() === true)) refresh();
  };
  check();
  const timer = win.setInterval(check, 1500);
  win.addEventListener("focus", check);
  doc.addEventListener("visibilitychange", check);
  return () => {
    win.clearInterval(timer);
    win.removeEventListener("focus", check);
    doc.removeEventListener("visibilitychange", check);
  };
}

const rows: ReadonlyArray<{ pane: Pane; titleKey: WebTranslationKey; descriptionKey?: WebTranslationKey }> = [
  { pane: "accessibility", titleKey: "settings.permissions.row.accessibility.title", descriptionKey: "settings.permissions.row.accessibility.description" },
  { pane: "screen-recording", titleKey: "settings.permissions.row.screenRecording.title", descriptionKey: "settings.permissions.row.screenRecording.description" },
  { pane: "notifications", titleKey: "settings.permissions.row.notifications.title" },
  { pane: "automation", titleKey: "settings.permissions.row.automation.title" },
  { pane: "input-monitoring", titleKey: "settings.permissions.row.inputMonitoring.title" },
  { pane: "full-disk-access", titleKey: "settings.permissions.row.fullDiskAccess.title" },
  { pane: "microphone", titleKey: "settings.permissions.row.microphone.title" },
];
export function PermissionsSettingsMain({ onOpenComputerUse }: { readonly onOpenComputerUse?: () => void } = {}) {
  const t = useWebT();
  const client = useClient();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [grants, setGrants] = useState<ComputerUsePermissions | null>(null);
  const [notification, setNotification] = useState<NotificationPermission | undefined>();
  const [error, setError] = useState<string | null>(null);
  const grantsRef = useRef<ComputerUsePermissions | null>(null);
  grantsRef.current = grants;
  const activeGuideRef = useRef<ActiveGuideState | null>(null);
  const pollEpochRef = useRef(0);
  useEffect(() => {
    const stop = client.watchPermissionsCapability(setEnabled);
    return () => {
      pollEpochRef.current += 1;
      activeGuideRef.current = null;
      stop();
    };
  }, [client]);
  useEffect(() => {
    let disposed = false;
    let checking = false;
    if (!enabled) {
      grantsRef.current = null;
      setGrants(null);
      if (enabled === false) activeGuideRef.current = null;
    }
    const refresh = () => {
      setNotification(typeof Notification === "undefined" ? undefined : Notification.permission);
      if (!enabled || checking) return;
      checking = true;
      void readComputerUsePermissions(true, (body) => client.command(body))
        .then((result) => {
          if (!disposed) {
            grantsRef.current = result;
            setGrants(result);
            setError(null);
            closeActiveGuideIfGranted(activeGuideRef, result);
          }
        })
        .catch(() => {
          if (!disposed) {
            grantsRef.current = null;
            setGrants(null);
            setError(webT("settings.permissions.checkFailed"));
          }
        })
        .finally(() => {
          checking = false;
        });
    };
    const stop = watchVisiblePermissions(refresh, window, document, () => isActiveGuideWatching(activeGuideRef));
    return () => {
      disposed = true;
      stop();
    };
  }, [client, enabled]);
  const guideTarget = resolvePermissionGuideTarget(grants);
  const open = (pane: Pane) => {
    const openSettings = window.goat2Desktop?.openSystemSettings;
    if (!openSettings) return;
    setError(null);
    const cuaPane: GuidePane | null = pane === "accessibility" || pane === "screen-recording" ? pane : null;
    const wasGranted = cuaPane !== null && isPaneGranted(grantsRef.current, cuaPane);
    const epoch = pollEpochRef.current;
    const promise = cuaPane !== null && guideTarget ? openSettings(pane, guideTarget) : openSettings(pane);
    void promise
      .then((opened) => {
        if (pollEpochRef.current !== epoch) return;
        if (!opened) {
          setError(t("settings.permissions.openSettingsFailed"));
          return;
        }
        if (cuaPane !== null && !wasGranted) {
          activeGuideRef.current = { pane: cuaPane, openedAt: Date.now() };
          closeActiveGuideIfGranted(activeGuideRef, grantsRef.current);
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setError(t("settings.permissions.openSettingsFailed"));
      });
  };
  const openGuide = (pane: GuidePane) => {
    const openPermissionGuide = window.goat2Desktop?.openPermissionGuide;
    if (!openPermissionGuide) return;
    setError(null);
    const wasGranted = isPaneGranted(grantsRef.current, pane);
    const epoch = pollEpochRef.current;
    const promise = guideTarget ? openPermissionGuide(pane, guideTarget) : openPermissionGuide(pane);
    void promise
      .then((opened) => {
        if (pollEpochRef.current !== epoch) return;
        if (!opened) {
          setError(t("settings.permissions.openSettingsFailed"));
          return;
        }
        if (!wasGranted) {
          activeGuideRef.current = { pane, openedAt: Date.now() };
          closeActiveGuideIfGranted(activeGuideRef, grantsRef.current);
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setError(t("settings.permissions.openSettingsFailed"));
      });
  };
  if (!permissionsAvailable()) return null;
  return <div data-settings-page="permissions" style={{ background: "var(--goat2-canvas, white)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
    <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 1180, padding: "28px 36px 48px" }}>
      <h1 style={{ ...text(20, INK, 600), margin: "0 0 16px" }}>{t("settings.permissions.title")}</h1>
      {onOpenComputerUse && <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16, padding: "10px 14px", marginBottom: 14, background: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 10 }}>
        <div style={{ minWidth: 0 }}><div style={text(13, INK, 500)}>{t("settings.permissions.computerUseLink.title")}</div><div style={text(12, MUTED)}>{t("settings.permissions.computerUseLink.description")}</div></div>
        <button type="button" data-open-computer-use="" onClick={onOpenComputerUse} style={{ background: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", flexShrink: 0, ...text(12, INK, 500) }}>{t("settings.permissions.computerUseLink.open")}</button>
      </div>}
      {error && <p role="alert" style={text(13, MUTED)}>{error}</p>}
      {grants?.enabled === false && <p data-permissions-disabled="" style={text(13, MUTED)}>{t("settings.permissions.disabled")}</p>}
      {grants?.needsRestart === true && <p role="status" data-permissions-restart="" style={text(13, "var(--goat2-status-warn, #C27A0E)")}>{t("settings.permissions.restartRequired", { app: grants.grantee?.name ?? "GOAT 2" })}</p>}
      {grants?.diagnosticReason?.trim() && <p role="status" data-permissions-diagnostic="" style={text(12, MUTED)}>{t("settings.permissions.helperDiagnostic", { reason: grants.diagnosticReason.trim() })}</p>}
      {grants?.nextStep?.trim() && <p style={text(13, MUTED)}>{grants.nextStep}</p>}
      {rows.map(({ pane, titleKey, descriptionKey }) => {
        const title = t(titleKey);
        const description = descriptionKey ? t(descriptionKey) : null;
        const status = pane === "accessibility" ? grantLabel(grants?.accessibility) : pane === "screen-recording" ? grantLabel(grants?.screenRecording) : pane === "notifications" ? notificationLabel(notification) : null;
        const grantee = grants?.grantee?.name && (pane === "accessibility" || pane === "screen-recording") ? grants.grantee.name : null;
        return <div key={pane} style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", borderBottom: "1px solid var(--goat2-line, #eee)" }}>
          <div style={{ flex: 1, minWidth: 0 }}><div style={text(13, INK, 500)}>{title}</div>{description && <div style={text(12, MUTED)}>{description}</div>}{status && <div style={text(12, MUTED)}>{grantee ? t("settings.permissions.statusWithApp", { status, app: grantee }) : status}</div>}</div>
          {(pane === "accessibility" || pane === "screen-recording") && <button type="button" aria-label={t("settings.permissions.openGuideAria", { permission: title })} disabled={!window.goat2Desktop?.openPermissionGuide} onClick={() => openGuide(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>{t("settings.permissions.openGuide")}</button>}
          <button type="button" aria-label={t("settings.permissions.openSettingsAria", { permission: title })} disabled={!window.goat2Desktop?.openSystemSettings} onClick={() => open(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>{t("settings.permissions.openSettings")}</button>
        </div>;
      })}
    </div>
  </div>;
}
