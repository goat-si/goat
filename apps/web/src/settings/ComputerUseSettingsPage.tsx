// Dedicated Settings > Computer use page (Lane C):
// Reuses GOAT 1's proven Computer Use connection/onboarding UX (ComputerUseSettings.tsx,
// ComputerUsePanel.tsx, CuaGrantSteps.tsx, CuaSetupDialog.logic.ts @ 916b5ccc1b2) while
// surfacing GOAT 2 helper-sharing diagnostics, live permission/lease status, and C5-47 Allowed Apps.
import { useEffect, useState, type CSSProperties } from "react";
import type { ThreadId } from "@goat2/contracts-rs";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import {
  DEFAULT_COMPUTER_USE_TOGGLE,
  cuaTroubleshootingTips,
  cuaWaitingHint,
  deriveComputerUseHelperStatus,
  formatCheckedAt,
  isSafeRevealPath,
  nonMacPlatformGuidance,
  resolveComputerUsePlatform,
  type ComputerUseHealthTone,
  type ComputerUseToggleCapability,
} from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { Chevron, FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { ComputerUseAllowedAppsCard } from "./ComputerUseAllowedAppsCard.tsx";
import { permissionsAvailable, watchVisiblePermissions } from "./PermissionsPage.tsx";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";

export { SETTINGS_COMPUTER_USE_PATH };

type PermissionPane = "accessibility" | "screen-recording";

const CARD_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
  padding: "16px 18px",
  display: "flex",
  flexDirection: "column",
  gap: 12,
};

const SECONDARY_BUTTON: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border-strong, #DADADA)",
  borderRadius: 6,
  cursor: "pointer",
  padding: "5px 10px",
  ...text(12, INK, 500),
};

const PERMISSION_ROWS: ReadonlyArray<{
  readonly pane: PermissionPane;
  readonly field: "accessibility" | "screenRecording";
  readonly title: string;
  readonly description: string;
}> = [
  {
    pane: "accessibility",
    field: "accessibility",
    title: "Accessibility",
    description: "Click, type, and read controls in other apps.",
  },
  {
    pane: "screen-recording",
    field: "screenRecording",
    title: "Screen & System Audio Recording",
    description: "See windows to decide what to do next.",
  },
];

function toneColor(tone: ComputerUseHealthTone): string {
  switch (tone) {
    case "ready":
      return "var(--goat2-status-ready, #1F9D55)";
    case "warn":
      return "var(--goat2-status-warn, #C27A0E)";
    case "danger":
      return "var(--goat2-danger, #D83A3A)";
    default:
      return MUTED;
  }
}

function StatusPill({ label, tone }: { readonly label: string; readonly tone: ComputerUseHealthTone }) {
  const color = toneColor(tone);
  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 999,
        padding: "2px 9px",
        ...text(11, INK, 600),
        whiteSpace: "nowrap",
      }}
    >
      <span
        aria-hidden="true"
        style={{
          width: 6,
          height: 6,
          borderRadius: 999,
          backgroundColor: color,
          flexShrink: 0,
        }}
      />
      {label}
    </span>
  );
}

function grantDisplay(value: ComputerUsePermissions["accessibility"] | undefined): {
  readonly label: string;
  readonly tone: ComputerUseHealthTone;
} {
  if (value === "granted") return { label: "Allowed", tone: "ready" };
  if (value === "missing") return { label: "Not allowed", tone: "warn" };
  return { label: "Not checked yet", tone: "muted" };
}

export interface ComputerUseSettingsMainProps {
  readonly onOpenPermissions?: () => void;
  readonly onOpenThread?: (threadId: ThreadId) => void;
  /** Optional host toggle capability override for future toggle-capable hosts & tests. */
  readonly toggleCapability?: ComputerUseToggleCapability;
  readonly onToggleEnabled?: (next: boolean) => Promise<string | null>;
}

export function ComputerUseSettingsMain({
  onOpenPermissions,
  onOpenThread,
  toggleCapability = DEFAULT_COMPUTER_USE_TOGGLE,
  onToggleEnabled,
}: ComputerUseSettingsMainProps = {}) {
  const client = useClient();
  const [permissionsCapability, setPermissionsCapability] = useState<boolean | null>(null);
  const [permissions, setPermissions] = useState<ComputerUsePermissions | null>(null);
  const [checkingNow, setCheckingNow] = useState(false);
  const [permissionsError, setPermissionsError] = useState<string | null>(null);
  const [openedGuidePane, setOpenedGuidePane] = useState<PermissionPane | null>(null);
  const [troubleshootingOpen, setTroubleshootingOpen] = useState(false);
  const [revealError, setRevealError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  const [enabledLocal, setEnabledLocal] = useState(toggleCapability.enabled);
  const [toggleSaving, setToggleSaving] = useState(false);
  const [toggleError, setToggleError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Keeps local toggle state synchronized when external capability prop changes.
  useEffect(() => {
    setEnabledLocal(toggleCapability.enabled);
  }, [toggleCapability.enabled]);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external HostClient host_status.computerUsePermissions capability feed.
  useEffect(() => client.watchPermissionsCapability(setPermissionsCapability), [client]);

  // oxlint-disable-next-line goat/react-effect-budget -- Polls host computer-use permissions only while mounted, visible, and focused.
  useEffect(() => {
    let disposed = false;
    let inFlight = false;
    if (!permissionsCapability) {
      setPermissions(null);
      setPermissionsError(null);
      setCheckingNow(false);
      return;
    }
    const refresh = () => {
      if (inFlight) return;
      inFlight = true;
      setCheckingNow(true);
      void readComputerUsePermissions(true, (body) => client.command(body))
        .then((result) => {
          if (!disposed) {
            setPermissions(result);
            setPermissionsError(null);
          }
        })
        .catch(() => {
          if (!disposed) {
            setPermissions(null);
            setPermissionsError("Could not check computer-use permissions. Try again.");
          }
        })
        .finally(() => {
          inFlight = false;
          if (!disposed) setCheckingNow(false);
        });
    };
    const stop = watchVisiblePermissions(refresh, window, document);
    return () => {
      disposed = true;
      stop();
    };
  }, [client, permissionsCapability, reloadNonce]);

  const desktopBridge = typeof window !== "undefined" ? window.goat2Desktop : undefined;
  const isLocalMacDesktop = desktopBridge?.platform === "darwin";
  const platform = resolveComputerUsePlatform(desktopBridge?.platform, permissions?.platform);
  const isMac = platform === "macos";
  const helper = deriveComputerUseHelperStatus(permissions, { capability: permissionsCapability });
  const checkedAtLabel = formatCheckedAt(helper.checkedAt);
  const canRevealInFinder =
    isLocalMacDesktop && isMac && typeof desktopBridge?.revealInFinder === "function" && isSafeRevealPath(helper.bundlePath);
  const canOpenGuide = isLocalMacDesktop && typeof desktopBridge?.openPermissionGuide === "function";
  const canOpenSettings = isLocalMacDesktop && typeof desktopBridge?.openSystemSettings === "function";
  const toggleSupported = toggleCapability.supported && typeof onToggleEnabled === "function";
  const effectiveEnabled = toggleSupported ? enabledLocal : toggleCapability.enabled;

  const handleToggle = (next: boolean) => {
    if (!toggleSupported || !onToggleEnabled || toggleSaving) return;
    setToggleError(null);
    setToggleSaving(true);
    void onToggleEnabled(next)
      .then((failure) => {
        if (failure === null) {
          setEnabledLocal(next);
        } else {
          setToggleError(failure);
        }
      })
      .catch((err: unknown) => {
        setToggleError(err instanceof Error ? err.message : "Could not save computer-use setting.");
      })
      .finally(() => {
        setToggleSaving(false);
      });
  };

  const handleRevealHelper = () => {
    const reveal = desktopBridge?.revealInFinder;
    const targetPath = helper.bundlePath;
    if (!reveal || !isSafeRevealPath(targetPath)) return;
    setRevealError(null);
    void reveal(targetPath).catch((err: unknown) => {
      setRevealError(err instanceof Error ? err.message : "Could not reveal helper in Finder.");
    });
  };

  const handleOpenGuide = (pane: PermissionPane) => {
    const openGuide = desktopBridge?.openPermissionGuide;
    if (!openGuide) return;
    setActionError(null);
    void openGuide(pane)
      .then((opened) => {
        if (opened) {
          setOpenedGuidePane(pane);
        } else {
          setActionError("Could not open the System Settings guide. Try again.");
        }
      })
      .catch(() => setActionError("Could not open the System Settings guide. Try again."));
  };

  const handleOpenSystemSettings = (pane: PermissionPane) => {
    const openSettings = desktopBridge?.openSystemSettings;
    if (!openSettings) return;
    setActionError(null);
    void openSettings(pane)
      .then((opened) => {
        if (!opened) {
          setActionError("Could not open System Settings. Try again.");
        }
      })
      .catch(() => setActionError("Could not open System Settings. Try again."));
  };

  const granteeLabel = helper.name ?? "GOAT Computer Use";
  const tips = cuaTroubleshootingTips({
    name: granteeLabel,
    bundleId: helper.bundleId,
    isHelperApp: helper.isHelperApp,
    source: helper.source,
  });

  return (
    <div
      data-settings-page="computer-use"
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        display: "flex",
        flex: "1 1 0%",
        justifyContent: "center",
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          width: "100%",
          maxWidth: 740,
          padding: "28px 32px 48px",
          display: "flex",
          flexDirection: "column",
          gap: 18,
        }}
      >
        <header style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 16 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>Computer use</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>
              Manage helper status, macOS permissions, and apps agents are allowed to control on this host.
            </p>
          </div>
          {permissionsAvailable() && onOpenPermissions ? (
            <button
              type="button"
              data-open-permissions=""
              onClick={onOpenPermissions}
              style={{ ...SECONDARY_BUTTON, flexShrink: 0 }}
            >
              All macOS permissions
            </button>
          ) : null}
        </header>

        {/* Enable Computer Use toggle card */}
        <section aria-label="Enable Computer Use" data-cua-toggle-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <span style={text(14, INK, 600)}>Enable Computer Use</span>
                {!toggleSupported ? (
                  <span
                    style={{
                      backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)",
                      borderRadius: 999,
                      padding: "1px 8px",
                      ...text(11, "var(--goat2-accent-blue, #0169CC)", 600),
                    }}
                  >
                    Enabled by default
                  </span>
                ) : null}
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                Let agents observe windows and interact with desktop apps you approve on this host.
              </p>
            </div>
            <Toggle
              label="Enable Computer Use"
              on={effectiveEnabled}
              disabled={!toggleSupported || toggleSaving}
              onChange={handleToggle}
            />
          </div>
          {!toggleSupported && toggleCapability.reason ? (
            <p style={{ ...text(12, FAINT), margin: 0 }}>{toggleCapability.reason}</p>
          ) : null}
          {toggleError ? (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {toggleError}
            </p>
          ) : null}
        </section>

        {/* Helper App Status Card */}
        <section aria-label="Helper app status" data-cua-helper-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Helper app</h2>
                <span
                  data-cua-helper-source={helper.source}
                  style={{
                    backgroundColor:
                      helper.source === "shared_nightly" || helper.source === "shared_goat"
                        ? "var(--goat2-banner-info-bg, #F4F7FE)"
                        : "var(--goat2-surface-muted, #F3F3F3)",
                    border: "1px solid var(--goat2-border, #ECECEC)",
                    borderRadius: 999,
                    padding: "2px 9px",
                    ...text(
                      11,
                      helper.source === "shared_nightly" || helper.source === "shared_goat"
                        ? "var(--goat2-accent-blue, #0169CC)"
                        : INK,
                      600,
                    ),
                  }}
                >
                  {helper.sourceBadge}
                </span>
                <StatusPill label={helper.healthLabel} tone={helper.healthTone} />
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {helper.name
                  ? `Active helper: ${helper.name}`
                  : "Waiting for host helper diagnostics."}
              </p>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
              {permissionsCapability === true ? (
                <button
                  type="button"
                  disabled={checkingNow}
                  onClick={() => setReloadNonce((n) => n + 1)}
                  style={{ ...SECONDARY_BUTTON, opacity: checkingNow ? 0.6 : 1 }}
                >
                  {checkingNow ? "Checking…" : "Check again"}
                </button>
              ) : null}
              <button
                type="button"
                data-helper-reveal=""
                aria-label="Show helper in Finder"
                disabled={!canRevealInFinder}
                onClick={handleRevealHelper}
                style={{
                  ...SECONDARY_BUTTON,
                  opacity: canRevealInFinder ? 1 : 0.5,
                  cursor: canRevealInFinder ? "pointer" : "default",
                }}
              >
                Show in Finder
              </button>
            </div>
          </div>

          <div
            style={{
              display: "grid",
              gridTemplateColumns: "minmax(110px, auto) 1fr",
              rowGap: 6,
              columnGap: 14,
              borderTop: `1px solid ${LINE}`,
              paddingTop: 10,
            }}
          >
            <span style={text(12, FAINT)}>Bundle ID</span>
            <span style={{ ...text(12, INK), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}>
              {helper.bundleId ?? "Not reported yet"}
            </span>

            <span style={text(12, FAINT)}>Version</span>
            <span style={text(12, INK)}>{helper.version ?? "Not reported by host"}</span>

            {helper.bundlePath ? (
              <>
                <span style={text(12, FAINT)}>Location</span>
                <span style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}>
                  {helper.bundlePath}
                </span>
              </>
            ) : null}

            <span style={text(12, FAINT)}>Diagnostics</span>
            <span style={text(12, MUTED)}>
              {helper.leaseSummary ?? "No active control lease"}
              {checkedAtLabel ? ` · Last checked ${checkedAtLabel}` : ""}
            </span>
          </div>

          {!canRevealInFinder ? (
            <p style={{ ...text(11, FAINT), margin: 0 }}>
              {!isLocalMacDesktop || !isMac
                ? "Show in Finder is available in the GOAT 2 desktop app on macOS."
                : typeof desktopBridge?.revealInFinder !== "function"
                  ? "Show in Finder is available in the GOAT 2 desktop app."
                  : "Show in Finder activates once the host reports the helper app path."}
            </p>
          ) : null}
          {revealError ? (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {revealError}
            </p>
          ) : null}
        </section>

        {/* macOS Permissions Checklist OR Non-macOS Graceful State */}
        {isMac ? (
          <section aria-label="macOS permissions" data-cua-permissions-card="" style={CARD_STYLE}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <h2 style={{ ...text(15, INK, 600), margin: 0 }}>macOS permissions</h2>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                Allow both permissions for {granteeLabel} in System Settings → Privacy &amp; Security.
              </p>
            </div>

            {permissionsError ? (
              <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                {permissionsError}
              </p>
            ) : null}
            {actionError ? (
              <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                {actionError}
              </p>
            ) : null}
            {permissions?.nextStep?.trim() ? (
              <div
                role="status"
                style={{
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  border: "1px solid var(--goat2-border, #ECECEC)",
                  borderRadius: 8,
                  padding: "8px 12px",
                  ...text(12, INK),
                }}
              >
                {permissions.nextStep}
              </div>
            ) : null}

            <div style={{ display: "flex", flexDirection: "column" }}>
              {PERMISSION_ROWS.map((row) => {
                const rawGrant = permissions?.[row.field];
                const badge = grantDisplay(rawGrant);
                const waiting = openedGuidePane === row.pane && rawGrant !== "granted";
                return (
                  <div
                    key={row.pane}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 8,
                      padding: "12px 0",
                      borderTop: `1px solid ${LINE}`,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
                      <div style={{ flex: "1 1 220px", minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                          <span style={text(13, INK, 500)}>{row.title}</span>
                          <StatusPill label={badge.label} tone={badge.tone} />
                        </div>
                        <span style={text(12, MUTED)}>{row.description}</span>
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                        <button
                          type="button"
                          aria-label={`Open guide for ${row.title}`}
                          disabled={!canOpenGuide}
                          onClick={() => handleOpenGuide(row.pane)}
                          style={{
                            ...SECONDARY_BUTTON,
                            opacity: canOpenGuide ? 1 : 0.5,
                            cursor: canOpenGuide ? "pointer" : "default",
                          }}
                        >
                          Open guide
                        </button>
                        <button
                          type="button"
                          aria-label={`Open System Settings for ${row.title}`}
                          disabled={!canOpenSettings}
                          onClick={() => handleOpenSystemSettings(row.pane)}
                          style={{
                            ...SECONDARY_BUTTON,
                            opacity: canOpenSettings ? 1 : 0.5,
                            cursor: canOpenSettings ? "pointer" : "default",
                          }}
                        >
                          Open System Settings
                        </button>
                      </div>
                    </div>
                    {waiting ? (
                      <p role="status" style={{ ...text(12, MUTED), margin: 0 }}>
                        {cuaWaitingHint({ name: granteeLabel, isHelperApp: helper.isHelperApp })}
                      </p>
                    ) : null}
                  </div>
                );
              })}
            </div>

            {!canOpenGuide && !canOpenSettings ? (
              <p style={{ ...text(11, FAINT), margin: 0 }}>
                Open GOAT 2 desktop on this Mac to launch the drag-to-System-Settings guide directly.
              </p>
            ) : null}

            {/* GOAT 1 "Still not allowed?" recovery disclosure */}
            <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>
              <button
                type="button"
                data-cua-troubleshooting-toggle=""
                aria-expanded={troubleshootingOpen}
                onClick={() => setTroubleshootingOpen((open) => !open)}
                style={{
                  all: "unset",
                  cursor: "pointer",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  ...text(12, MUTED, 500),
                }}
              >
                <Chevron open={troubleshootingOpen} />
                <span>Still not allowed?</span>
              </button>
              {troubleshootingOpen ? (
                <div
                  data-cua-troubleshooting-panel=""
                  style={{
                    marginTop: 10,
                    display: "flex",
                    flexDirection: "column",
                    gap: 10,
                    backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                    border: "1px solid var(--goat2-border, #ECECEC)",
                    borderRadius: 8,
                    padding: "12px 14px",
                  }}
                >
                  <ul style={{ margin: 0, paddingLeft: 18, display: "flex", flexDirection: "column", gap: 6 }}>
                    {tips.map((tip) => (
                      <li key={tip} style={text(12, MUTED)}>
                        {tip}
                      </li>
                    ))}
                  </ul>
                  <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                    {helper.bundlePath ? (
                      <p style={{ ...text(12, MUTED), margin: 0 }}>
                        GOAT 2 is checking the copy at{" "}
                        <code style={{ overflowWrap: "anywhere" }}>{helper.bundlePath}</code>.
                      </p>
                    ) : null}
                    {helper.bundleId ? (
                      <p style={{ ...text(12, MUTED), margin: 0 }}>
                        {helper.bundlePath ? "Its bundle ID is" : "GOAT 2 is checking the app with bundle ID"}{" "}
                        <code>{helper.bundleId}</code>.
                      </p>
                    ) : null}
                  </div>
                  {canRevealInFinder ? (
                    <div>
                      <button
                        type="button"
                        onClick={handleRevealHelper}
                        style={SECONDARY_BUTTON}
                      >
                        Show {granteeLabel} in Finder
                      </button>
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>
          </section>
        ) : (
          <section aria-label="Platform permissions" data-cua-non-mac="" style={CARD_STYLE}>
            <h2 style={{ ...text(15, INK, 600), margin: 0 }}>
              {nonMacPlatformGuidance(platform).title}
            </h2>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {nonMacPlatformGuidance(platform).detail}
            </p>
          </section>
        )}

        {/* Unified C5-47 Allowed Apps & Revoke */}
        <ComputerUseAllowedAppsCard {...(onOpenThread ? { onOpenThread } : {})} />
      </div>
    </div>
  );
}
