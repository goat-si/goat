import { useLatestRef } from "../lib/useLatest.ts";
// GOAT 1 CuaSetupDialog.logic.ts:113-122 and CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2.
// Notification permission handling: GOAT 1 NotificationSettings.tsx:49-76 @ 916b5ccc1b2.
// C5-44 identifies the app whose grants are reported; v1 passes a target to MacPermissions.ts:31-43 @ 916b5ccc1b2.
import { useEffect, useRef, useState } from "react";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { useClient } from "../host/HostProvider.tsx";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import { resolveComputerUsePlatform, resolvePermissionGuideTarget } from "../host/computerUseViewModel.ts";
import {
  allowComputerUsePane,
  canRequestHelperPermission,
  promptGrantedPane,
} from "../host/computerUsePermissionRequest.ts";
import { useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import type { Goat2DesktopBridge } from "../env.d.ts";
import { CARD_SURFACE } from "../cardSurface.ts";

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

export const permissionsAvailable = () => {
  if (typeof window === "undefined") return false;
  const platform = window.goat2Desktop?.platform;
  return platform === "darwin" || platform === "win32" || platform === "linux";
};

const WINDOWS_DEFAULT_URIS = {
  accessibility: "ms-settings:easeofaccess",
  capture: "ms-settings:privacy-graphics",
  notifications: "ms-settings:notifications",
  microphone: "ms-settings:privacy-microphone",
} as const;

const WINDOWS_SETTINGS_URI_ALLOWLIST: ReadonlySet<string> = new Set([
  "ms-settings:easeofaccess",
  "ms-settings:easeofaccess-narrator",
  "ms-settings:privacy-graphics",
  "ms-settings:privacy-graphics-captureprogrammatic",
  "ms-settings:notifications",
  "ms-settings:privacy-microphone",
]);

export function resolveWindowsSettingsUri(
  hostUrl: string | null | undefined,
  fallback: string,
): string {
  if (typeof hostUrl === "string" && !/[\u0000-\u001f\u007f]/.test(hostUrl)) {
    const normalized = hostUrl.trim().toLowerCase();
    if (WINDOWS_SETTINGS_URI_ALLOWLIST.has(normalized)) {
      return normalized;
    }
  }
  return fallback;
}
export function grantLabel(value: ComputerUsePermissions["accessibility"] | undefined): string {
  return webT(
    value === "granted"
      ? "settings.permissions.grant.granted"
      : value === "missing"
        ? "settings.permissions.grant.missing"
        : "settings.permissions.grant.unknown",
  );
}
/**
 * This page runs only in the desktop app, where the renderer's Notification.permission comes from Electron's session
 * permission handler and never from the OS (macOS answers through UNUserNotificationCenter, which Electron 45 does not
 * expose). The row points at the system's settings instead of repeating an answer it cannot read
 * (docs/design/macos-first-run-update.md finding 5; backlog P2 "Notification permission state on macOS").
 */
export function notificationLabel(): string {
  return webT("settings.permissions.notification.system");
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
  const unsubWake = (win as Window & { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop?.onSystemWake?.(check);
  return () => {
    win.clearInterval(timer);
    win.removeEventListener("focus", check);
    doc.removeEventListener("visibilitychange", check);
    unsubWake?.();
  };
}

/** The permissions are the rows of one card; its hairlines start at the text. */
const ROWS_CARD = { ...CARD_SURFACE, padding: "4px 16px" } as const;

const rows: ReadonlyArray<{ pane: Pane; titleKey: WebTranslationKey; descriptionKey?: WebTranslationKey }> = [
  { pane: "accessibility", titleKey: "settings.permissions.row.accessibility.title", descriptionKey: "settings.permissions.row.accessibility.description" },
  { pane: "screen-recording", titleKey: "settings.permissions.row.screenRecording.title", descriptionKey: "settings.permissions.row.screenRecording.description" },
  { pane: "notifications", titleKey: "settings.permissions.row.notifications.title" },
  { pane: "automation", titleKey: "settings.permissions.row.automation.title" },
  { pane: "input-monitoring", titleKey: "settings.permissions.row.inputMonitoring.title" },
  { pane: "full-disk-access", titleKey: "settings.permissions.row.fullDiskAccess.title" },
  { pane: "microphone", titleKey: "settings.permissions.row.microphone.title" },
];
export function PermissionsSettingsMain({
  onOpenComputerUse,
  embedded = false,
}: {
  readonly onOpenComputerUse?: () => void;
  readonly embedded?: boolean | undefined;
} = {}) {
  const t = useWebT();
  const client = useClient();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [grants, setGrants] = useState<ComputerUsePermissions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [copyFailedId, setCopyFailedId] = useState<string | null>(null);
  const copyAttemptRef = useRef(0);
  const copiedTimerRef = useRef<number | null>(null);
  const [recheckNonce, setRecheckNonce] = useState(0);
  const [rechecking, setRechecking] = useState(false);
  const grantsRef = useLatestRef(grants);
  const activeGuideRef = useRef<ActiveGuideState | null>(null);
  const pollEpochRef = useRef(0);
  useEffect(() => {
    const stop = client.watchPermissionsCapability(setEnabled);
    return () => {
      pollEpochRef.current += 1;
      activeGuideRef.current = null;
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = null;
      }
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
          if (!disposed) setRechecking(false);
        });
    };
    const stop = watchVisiblePermissions(refresh, window, document, () => isActiveGuideWatching(activeGuideRef));
    return () => {
      disposed = true;
      stop();
    };
  }, [client, enabled, recheckNonce]);
  const guideTarget = resolvePermissionGuideTarget(grants);
  const open = (pane: Pane) => {
    const openSettings = window.goat2Desktop?.openSystemSettings;
    if (!openSettings) return;
    setError(null);
    const cuaPane: GuidePane | null = pane === "accessibility" || pane === "screen-recording" ? pane : null;
    const wasGranted = cuaPane !== null && isPaneGranted(grantsRef.current, cuaPane);
    const epoch = pollEpochRef.current;
    // Computer use panes go through the helper's own macOS prompt first (same path as Settings >
    // Computer use), so its switch exists before System Settings opens on the helper copy.
    const promise: Promise<boolean> =
      cuaPane !== null && canRequestHelperPermission(window.goat2Desktop)
        ? allowComputerUsePane(cuaPane, window.goat2Desktop, { via: "settings", fallbackTarget: guideTarget }).then(
            ({ outcome, opened }) => opened || promptGrantedPane(outcome, cuaPane),
          )
        : cuaPane !== null && guideTarget
          ? openSettings(pane, guideTarget)
          : openSettings(pane);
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
  const platform = resolveComputerUsePlatform(window.goat2Desktop?.platform, grants?.platform);
  const copyText = (id: string, value: string) => {
    const attempt = ++copyAttemptRef.current;
    setCopiedId(null);
    setCopyFailedId(null);
    writeClipboardText(value).then(
      () => {
        if (attempt !== copyAttemptRef.current) return;
        setCopiedId(id);
        if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = window.setTimeout(() => {
          setCopiedId(null);
          copiedTimerRef.current = null;
        }, 2000);
      },
      () => {
        if (attempt === copyAttemptRef.current) setCopyFailedId(id);
      },
    );
  };
  const copyFailure = (id: string) =>
    copyFailedId === id ? (
      <div role="alert" data-permissions-copy-failed={id} style={{ flexBasis: "100%", ...text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))") }}>
        {t("settings.permissions.copyFailed")}
      </div>
    ) : null;
  const hasMacOnlyOpenSystemSettings = typeof window.goat2Desktop?.openSystemSettings === "function";
  const windowsRows: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly description: string;
    readonly status: string | null;
    readonly uri: string;
  }> = [
    {
      id: "accessibility",
      title: t("settings.permissions.windows.accessibility.title"),
      description: t("settings.permissions.windows.accessibility.description"),
      status: grantLabel(grants?.accessibility),
      uri: resolveWindowsSettingsUri(grants?.panes?.accessibility?.url, WINDOWS_DEFAULT_URIS.accessibility),
    },
    {
      id: "capture",
      title: t("settings.permissions.windows.capture.title"),
      description: t("settings.permissions.windows.capture.description"),
      status: grantLabel(grants?.screenRecording),
      uri: resolveWindowsSettingsUri(grants?.panes?.screenRecording?.url, WINDOWS_DEFAULT_URIS.capture),
    },
    {
      id: "notifications",
      title: t("settings.permissions.row.notifications.title"),
      description: t("settings.permissions.windows.notifications.description"),
      status: notificationLabel(),
      uri: WINDOWS_DEFAULT_URIS.notifications,
    },
    {
      id: "microphone",
      title: t("settings.permissions.row.microphone.title"),
      description: t("settings.permissions.windows.microphone.description"),
      status: null,
      uri: WINDOWS_DEFAULT_URIS.microphone,
    },
  ];
  const linuxRows: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly description: string;
    readonly status: string | null;
    readonly command: string;
  }> = [
    {
      id: "atspi",
      title: t("settings.permissions.linux.atspi.title"),
      description: t("settings.permissions.linux.atspi.description"),
      status: grantLabel(grants?.accessibility),
      command: "gsettings set org.gnome.desktop.interface toolkit-accessibility true",
    },
    {
      id: "capture",
      title: t("settings.permissions.linux.capture.title"),
      description: t("settings.permissions.linux.capture.description"),
      status: grantLabel(grants?.screenRecording),
      command: "setsid xcompmgr >/dev/null 2>&1 &",
    },
    {
      id: "notifications",
      title: t("settings.permissions.row.notifications.title"),
      description: t("settings.permissions.linux.notifications.description"),
      status: notificationLabel(),
      command: "gnome-control-center notifications",
    },
    {
      id: "microphone",
      title: t("settings.permissions.row.microphone.title"),
      description: t("settings.permissions.linux.microphone.description"),
      status: null,
      command: "gnome-control-center sound",
    },
  ];
  return <div data-settings-page="permissions" data-permissions-platform={platform} style={{ display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, ...(embedded ? {} : { overflow: "auto" }) }}>
    <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: embedded ? "20px 28px 48px" : "28px 28px 48px" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, marginBottom: 16 }}>
        <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{t("settings.permissions.title")}</h1>
        {enabled ? (
          <button
            type="button"
            data-permissions-recheck=""
            disabled={rechecking}
            onClick={() => {
              setRechecking(true);
              setRecheckNonce((n) => n + 1);
            }}
            style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: rechecking ? "default" : "pointer", opacity: rechecking ? 0.6 : 1, padding: "5px 10px", ...text(12, INK, 500) }}
          >
            {t("settings.permissions.recheck")}
          </button>
        ) : null}
      </div>
      {platform === "macos" && (grants?.accessibility === "missing" || grants?.screenRecording === "missing") ? (
        <p data-permissions-mac-recovery="" style={{ ...text(12, MUTED), margin: "0 0 12px" }}>
          {t("settings.permissions.macRecoveryHint")}
        </p>
      ) : null}
      {onOpenComputerUse && <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16, padding: "10px 14px", marginBottom: 14, ...CARD_SURFACE }}>
        <div style={{ minWidth: 0 }}><div style={text(13, INK, 500)}>{t("settings.permissions.computerUseLink.title")}</div><div style={text(12, MUTED)}>{t("settings.permissions.computerUseLink.description")}</div></div>
        <button type="button" data-open-computer-use="" onClick={onOpenComputerUse} style={{ background: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", flexShrink: 0, ...text(12, INK, 500) }}>{t("settings.permissions.computerUseLink.open")}</button>
      </div>}
      {error && <p role="alert" style={text(13, "var(--goat2-danger-text, var(--goat2-danger, #B42318))")}>{error}</p>}
      {grants?.enabled === false && <p data-permissions-disabled="" style={text(13, MUTED)}>{t("settings.permissions.disabled")}</p>}
      {grants?.needsRestart === true && <p role="status" data-permissions-restart="" style={text(13, "var(--goat2-status-warn, #C27A0E)")}>{platform === "macos" ? t("settings.permissions.restartRequired", { app: grants.grantee?.name ?? "GOAT 2" }) : t("settings.computerUse.summary.restartGeneric")}</p>}
      {grants?.diagnosticReason?.trim() && <p role="status" data-permissions-diagnostic="" style={text(12, MUTED)}>{t("settings.permissions.helperDiagnostic", { reason: grants.diagnosticReason.trim() })}</p>}
      {grants?.nextStep?.trim() && <p style={text(13, MUTED)}>{grants.nextStep}</p>}
      {platform === "macos" ? <div data-permissions-macos="" style={ROWS_CARD}>{rows.map(({ pane, titleKey, descriptionKey }, index) => {
        const title = t(titleKey);
        const description = descriptionKey ? t(descriptionKey) : null;
        const status = pane === "accessibility" ? grantLabel(grants?.accessibility) : pane === "screen-recording" ? grantLabel(grants?.screenRecording) : pane === "notifications" ? notificationLabel() : null;
        const grantee = grants?.grantee?.name && (pane === "accessibility" || pane === "screen-recording") ? grants.grantee.name : null;
        return <div key={pane} style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", ...(index > 0 ? { borderTop: "1px solid var(--goat2-line, #eee)" } : {}) }}>
          <div style={{ flex: 1, minWidth: 0 }}><div style={text(13, INK, 500)}>{title}</div>{description && <div style={text(12, MUTED)}>{description}</div>}{status && <div style={text(12, MUTED)}>{grantee ? t("settings.permissions.statusWithApp", { status, app: grantee }) : status}</div>}</div>
          {(pane === "accessibility" || pane === "screen-recording") && <button type="button" aria-label={t("settings.permissions.openGuideAria", { permission: title })} disabled={!window.goat2Desktop?.openPermissionGuide} onClick={() => openGuide(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>{t("settings.permissions.openGuide")}</button>}
          <button type="button" aria-label={t("settings.permissions.openSettingsAria", { permission: title })} disabled={!window.goat2Desktop?.openSystemSettings} onClick={() => open(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>{t("settings.permissions.openSettings")}</button>
        </div>;
      })}</div> : platform === "windows" ? (
        <div data-permissions-windows="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <p style={{ ...text(12, MUTED), margin: "0 0 6px" }}>{t("settings.permissions.windows.subtitle")}</p>
          <div style={ROWS_CARD}>{windowsRows.map((row, index) => (
            <div key={row.id} data-permissions-row={row.id} data-os-settings-uri={row.uri} style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", ...(index > 0 ? { borderTop: "1px solid var(--goat2-line, #eee)" } : {}), flexWrap: "wrap" }}>
              <div style={{ flex: "1 1 240px", minWidth: 0, display: "flex", flexDirection: "column", gap: 3 }}>
                <div style={text(13, INK, 500)}>{row.title}</div>
                <div style={text(12, MUTED)}>{row.description}</div>
                {row.status ? <div style={text(12, MUTED)}>{row.status}</div> : null}
                <code style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}>{row.uri}</code>
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                {!hasMacOnlyOpenSystemSettings ? (
                  <a
                    href={row.uri}
                    data-permissions-deeplink={row.id}
                    style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", textDecoration: "none", ...text(12, INK, 500) }}
                  >
                    {t("settings.permissions.windows.openSettings")}
                  </a>
                ) : null}
                <button
                  type="button"
                  data-permissions-copy-uri={row.id}
                  onClick={() => copyText(row.id, row.uri)}
                  style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}
                >
                  {copiedId === row.id ? t("settings.permissions.windows.copiedUri") : t("settings.permissions.windows.copyUri")}
                </button>
              </div>
              {copyFailure(row.id)}
            </div>
          ))}</div>
        </div>
      ) : (
        <div data-permissions-linux="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <p style={{ ...text(12, MUTED), margin: "0 0 6px" }}>{t("settings.permissions.linux.subtitle")}</p>
          <div style={ROWS_CARD}>{linuxRows.map((row, index) => (
            <div key={row.id} data-permissions-row={row.id} style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", ...(index > 0 ? { borderTop: "1px solid var(--goat2-line, #eee)" } : {}), flexWrap: "wrap" }}>
              <div style={{ flex: "1 1 240px", minWidth: 0, display: "flex", flexDirection: "column", gap: 3 }}>
                <div style={text(13, INK, 500)}>{row.title}</div>
                <div style={text(12, MUTED)}>{row.description}</div>
                {row.status ? <div style={text(12, MUTED)}>{row.status}</div> : null}
                <code data-permissions-command={row.id} style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}>{row.command}</code>
              </div>
              <button
                type="button"
                data-permissions-copy-command={row.id}
                onClick={() => copyText(row.id, row.command)}
                style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: "var(--radius-mark)", cursor: "pointer", padding: "5px 10px", flexShrink: 0, ...text(12, INK, 500) }}
              >
                {copiedId === row.id ? t("settings.computerUse.readiness.copiedCommand") : t("settings.computerUse.readiness.copyCommand")}
              </button>
              {copyFailure(row.id)}
            </div>
          ))}</div>
        </div>
      )}
    </div>
  </div>;
}
