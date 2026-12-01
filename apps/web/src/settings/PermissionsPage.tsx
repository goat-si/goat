// GOAT 1 CuaSetupDialog.logic.ts:113-122 and CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2.
// Notification permission handling: GOAT 1 NotificationSettings.tsx:49-76 @ 916b5ccc1b2.
// C5-44 identifies the app whose grants are reported; v1 passes a target to MacPermissions.ts:31-43 @ 916b5ccc1b2.
import { useEffect, useState } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import type { Goat2DesktopBridge } from "../env.d.ts";

export const SETTINGS_PERMISSIONS_PATH = "/settings/permissions";
type Pane = Parameters<NonNullable<Goat2DesktopBridge["openSystemSettings"]>>[0];
export const permissionsAvailable = () => typeof window !== "undefined" && window.goat2Desktop?.platform === "darwin";
export function grantLabel(value: ComputerUsePermissions["accessibility"] | undefined): string {
  return value === "granted" ? "Granted" : value === "missing" ? "Not granted" : "Not checked yet";
}
export function notificationLabel(value: NotificationPermission | undefined): string {
  return value === "granted" ? "Granted" : value === "denied" ? "Denied" : value === "default" ? "Not asked" : "Unavailable";
}

/** Timer and event listeners live only while the page is mounted. */
export function watchVisiblePermissions(refresh: () => void, win: Window, doc: Document): () => void {
  const check = () => { if (doc.visibilityState !== "hidden" && doc.hasFocus()) refresh(); };
  check();
  const timer = win.setInterval(check, 1500);
  win.addEventListener("focus", check);
  doc.addEventListener("visibilitychange", check);
  return () => { win.clearInterval(timer); win.removeEventListener("focus", check); doc.removeEventListener("visibilitychange", check); };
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
  const client = useClient();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [grants, setGrants] = useState<ComputerUsePermissions | null>(null);
  const [notification, setNotification] = useState<NotificationPermission | undefined>();
  const [error, setError] = useState<string | null>(null);
  useEffect(() => client.watchPermissionsCapability(setEnabled), [client]);
  useEffect(() => {
    let disposed = false;
    let checking = false;
    if (!enabled) setGrants(null);
    const refresh = () => {
      setNotification(typeof Notification === "undefined" ? undefined : Notification.permission);
      if (!enabled || checking) return;
      checking = true;
      void readComputerUsePermissions(true, (body) => client.command(body)).then((result) => {
        if (!disposed) { setGrants(result); setError(null); }
      }).catch(() => { if (!disposed) { setGrants(null); setError("Could not check permissions. Try again."); } }).finally(() => { checking = false; });
    };
    const stop = watchVisiblePermissions(refresh, window, document);
    return () => { disposed = true; stop(); };
  }, [client, enabled]);
  const open = (pane: Pane) => {
    setError(null);
    void window.goat2Desktop?.openSystemSettings?.(pane).then((opened) => {
      if (!opened) setError("Could not open System Settings. Try again.");
    }).catch(() => setError("Could not open System Settings. Try again."));
  };
  const openGuide = (pane: "accessibility" | "screen-recording") => {
    setError(null);
    void window.goat2Desktop?.openPermissionGuide?.(pane).then((opened) => {
      if (!opened) setError("Could not open System Settings. Try again.");
    }).catch(() => setError("Could not open System Settings. Try again."));
  };
  if (!permissionsAvailable()) return null;
  return <div data-settings-page="permissions" style={{ background: "var(--goat2-canvas, white)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
    <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px" }}>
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
