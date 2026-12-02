// GOAT 1 CuaSetupDialog.logic.ts:113-122 and CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2.
// Notification permission handling: GOAT 1 NotificationSettings.tsx:49-76 @ 916b5ccc1b2.
// C5-44 identifies the app whose grants are reported; v1 passes a target to MacPermissions.ts:31-43 @ 916b5ccc1b2.
import { useEffect, useRef, useState } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import { resolvePermissionGuideTarget } from "../host/computerUseViewModel.ts";
import { useWebT } from "../i18n/index.ts";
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
  return value === "granted" ? "Granted" : value === "missing" ? "Not granted" : "Not checked yet";
}
export function notificationLabel(value: NotificationPermission | undefined): string {
  return value === "granted" ? "Granted" : value === "denied" ? "Denied" : value === "default" ? "Not asked" : "Unavailable";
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

const rows: ReadonlyArray<{ pane: Pane; title: string; description?: string }> = [
  { pane: "accessibility", title: "Accessibility", description: "Click, type, and read controls in other apps." },
  { pane: "screen-recording", title: "Screen & System Audio Recording", description: "See windows to decide what to do next." },
  { pane: "notifications", title: "Notifications" },
  { pane: "automation", title: "Automation" },
  { pane: "input-monitoring", title: "Input Monitoring" },
  { pane: "full-disk-access", title: "Full Disk Access" },
  { pane: "microphone", title: "Microphone" },
];
export function PermissionsSettingsMain({ onOpenComputerUse }: { readonly onOpenComputerUse?: () => void } = {}) {
  const webT = useWebT();
  const available = permissionsAvailable();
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
    if (!available) return;
    const stop = client.watchPermissionsCapability(setEnabled);
    return () => {
      pollEpochRef.current += 1;
      activeGuideRef.current = null;
      stop();
    };
  }, [available, client]);
  useEffect(() => {
    if (!available) return;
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
            setError("Could not check permissions. Try again.");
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
  }, [available, client, enabled]);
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
          setError("Could not open System Settings. Try again.");
          return;
        }
        if (cuaPane !== null && !wasGranted) {
          activeGuideRef.current = { pane: cuaPane, openedAt: Date.now() };
          closeActiveGuideIfGranted(activeGuideRef, grantsRef.current);
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setError("Could not open System Settings. Try again.");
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
          setError("Could not open System Settings. Try again.");
          return;
        }
        if (!wasGranted) {
          activeGuideRef.current = { pane, openedAt: Date.now() };
          closeActiveGuideIfGranted(activeGuideRef, grantsRef.current);
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setError("Could not open System Settings. Try again.");
      });
  };
  if (!available) {
    return (
      <div data-settings-page="permissions" style={{ background: "var(--goat2-canvas, white)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
        <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 1180, padding: "28px 36px 48px" }}>
          <h1 style={{ ...text(20, INK, 600), margin: "0 0 16px" }}>{webT("settings.permissions.title")}</h1>
          {onOpenComputerUse && (
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16, padding: "10px 14px", marginBottom: 14, background: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 10 }}>
              <div style={{ minWidth: 0 }}>
                <div style={text(13, INK, 500)}>Computer use helper &amp; allowed apps</div>
                <div style={text(12, MUTED)}>Check helper sharing status, troubleshooting steps, and per-conversation app grants.</div>
              </div>
              <button type="button" data-open-computer-use="" onClick={onOpenComputerUse} style={{ background: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", flexShrink: 0, ...text(12, INK, 500) }}>Open Computer use</button>
            </div>
          )}
          <section
            data-permissions-unavailable=""
            style={{
              background: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 12,
              display: "flex",
              flexDirection: "column",
              gap: 6,
              padding: "18px 20px",
            }}
          >
            <div style={text(14, INK, 600)}>{webT("settings.permissions.macosOnlyTitle")}</div>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.permissions.macosOnlyDetail")}</p>
          </section>
        </div>
      </div>
    );
  }
  return <div data-settings-page="permissions" style={{ background: "var(--goat2-canvas, white)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
    <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 1180, padding: "28px 36px 48px" }}>
      <h1 style={{ ...text(20, INK, 600), margin: "0 0 16px" }}>Permissions</h1>
      {onOpenComputerUse && <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16, padding: "10px 14px", marginBottom: 14, background: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 10 }}>
        <div style={{ minWidth: 0 }}><div style={text(13, INK, 500)}>Computer use helper &amp; allowed apps</div><div style={text(12, MUTED)}>Check helper sharing status, troubleshooting steps, and per-conversation app grants.</div></div>
        <button type="button" data-open-computer-use="" onClick={onOpenComputerUse} style={{ background: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", flexShrink: 0, ...text(12, INK, 500) }}>Open Computer use</button>
      </div>}
      {error && <p role="alert" style={text(13, MUTED)}>{error}</p>}
      {grants?.enabled === false && <p data-permissions-disabled="" style={text(13, MUTED)}>Computer use is turned off on this host. Re-enable it in Settings › Computer use.</p>}
      {grants?.needsRestart === true && <p role="status" data-permissions-restart="" style={text(13, "var(--goat2-status-warn, #C27A0E)")}>Restart required: quit and reopen {grants.grantee?.name ?? "GOAT 2"} so macOS applies newly granted Screen Recording permissions.</p>}
      {grants?.diagnosticReason?.trim() && <p role="status" data-permissions-diagnostic="" style={text(12, MUTED)}>Helper diagnostic: {grants.diagnosticReason.trim()}</p>}
      {grants?.nextStep?.trim() && <p style={text(13, MUTED)}>{grants.nextStep}</p>}
      {rows.map(({ pane, title, description }) => {
        const status = pane === "accessibility" ? grantLabel(grants?.accessibility) : pane === "screen-recording" ? grantLabel(grants?.screenRecording) : pane === "notifications" ? notificationLabel(notification) : null;
        return <div key={pane} style={{ display: "flex", alignItems: "center", gap: 16, padding: "12px 0", borderBottom: "1px solid var(--goat2-line, #eee)" }}>
          <div style={{ flex: 1, minWidth: 0 }}><div style={text(13, INK, 500)}>{title}</div>{description && <div style={text(12, MUTED)}>{description}</div>}{status && <div style={text(12, MUTED)}>{status}{grants?.grantee?.name && (pane === "accessibility" || pane === "screen-recording") ? ` · ${grants.grantee.name}` : ""}</div>}</div>
          {(pane === "accessibility" || pane === "screen-recording") && <button type="button" aria-label={`Open guide for ${title}`} disabled={!window.goat2Desktop?.openPermissionGuide} onClick={() => openGuide(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>Open guide</button>}
          <button type="button" aria-label={`Open System Settings for ${title}`} disabled={!window.goat2Desktop?.openSystemSettings} onClick={() => open(pane)} style={{ background: "var(--goat2-surface, white)", border: "1px solid var(--goat2-border-strong, #dadada)", borderRadius: 6, cursor: "pointer", padding: "5px 10px", ...text(12, INK, 500) }}>Open System Settings</button>
        </div>;
      })}
    </div>
  </div>;
}
