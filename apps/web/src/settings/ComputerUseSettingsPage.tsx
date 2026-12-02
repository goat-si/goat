// Dedicated Settings > Computer use page:
// Wires HostSettings computer-use & cursor options, ComputerUsePermissions helper readiness,
// macOS permission setup guidance, and per-thread Allowed Apps management.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import type { ThreadId } from "@goat2/contracts-rs";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import {
  cuaTroubleshootingTips,
  cuaWaitingHint,
  deriveComputerUseHelperStatus,
  formatCheckedAt,
  isSafeRevealPath,
  nonMacPlatformGuidance,
  resolveComputerUseCursorSettings,
  resolveComputerUsePlatform,
  resolvePermissionGuideTarget,
  type ComputerUseHealthTone,
  type HostSettingsWithCursor,
} from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { Chevron, FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { updateAgentCursorSettings } from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { ComputerUseAllowedAppsCard } from "./ComputerUseAllowedAppsCard.tsx";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";
import {
  closeActiveGuideIfGranted,
  isActiveGuideWatching,
  isPaneGranted,
  permissionsAvailable,
  watchVisiblePermissions,
  type ActiveGuideState,
  type GuidePane,
} from "./PermissionsPage.tsx";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";

export { SETTINGS_COMPUTER_USE_PATH };

type PermissionPane = GuidePane;
type SettingsFeedStatus = "loading" | "live" | "unavailable";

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

function initialSettingsStatus(client: ReturnType<typeof useClient>): SettingsFeedStatus {
  const snap = client.getSnapshot();
  if (snap.connection === "closed") return "unavailable";
  if (snap.connection === "connecting" && snap.everConnected) return "unavailable";
  return "loading";
}

export interface ComputerUseSettingsMainProps {
  readonly onOpenPermissions?: () => void;
  readonly onOpenThread?: (threadId: ThreadId) => void;
}

export function ComputerUseSettingsMain({
  onOpenPermissions,
  onOpenThread,
}: ComputerUseSettingsMainProps = {}) {
  const client = useClient();
  const [hostSettings, setHostSettings] = useState<HostSettingsWithCursor | null>(null);
  const [settingsStatus, setSettingsStatus] = useState<SettingsFeedStatus>(() => initialSettingsStatus(client));
  const [pendingEnabled, setPendingEnabled] = useState<boolean | null>(null);
  const [toggleSaving, setToggleSaving] = useState(false);
  const [toggleError, setToggleError] = useState<string | null>(null);

  const [permissionsCapability, setPermissionsCapability] = useState<boolean | null>(null);
  const [permissions, setPermissions] = useState<ComputerUsePermissions | null>(null);
  const [checkingNow, setCheckingNow] = useState(false);
  const [permissionsError, setPermissionsError] = useState<string | null>(null);
  const [openedGuidePane, setOpenedGuidePane] = useState<PermissionPane | null>(null);
  const [troubleshootingOpen, setTroubleshootingOpen] = useState(false);
  const [revealError, setRevealError] = useState<string | null>(null);
  const [copiedPath, setCopiedPath] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  const mountedClientRef = useRef(client);
  mountedClientRef.current = client;
  const saveSeqRef = useRef(0);
  const permissionsCapabilityRef = useRef(permissionsCapability);
  permissionsCapabilityRef.current = permissionsCapability;
  const permissionsRef = useRef<ComputerUsePermissions | null>(null);
  permissionsRef.current = permissions;
  const activeGuideRef = useRef<ActiveGuideState | null>(null);
  const pollEpochRef = useRef(0);
  const copiedTimerRef = useRef<number | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external HostClient settings, connection, and permissions capability feeds.
  useEffect(() => {
    saveSeqRef.current += 1;
    setHostSettings(null);
    setPendingEnabled(null);
    setToggleSaving(false);
    setToggleError(null);
    setSettingsStatus(initialSettingsStatus(client));

    let active = true;
    let refused = false;
    let latest: HostSettingsWithCursor | null = null;
    let inWatchInit = true;

    const syncStatus = () => {
      if (!active) return;
      const snap = client.getSnapshot();
      if (snap.connection !== "open") {
        refused = false;
        latest = null;
        if (snap.connection === "closed") {
          setSettingsStatus("unavailable");
        } else {
          setSettingsStatus(snap.everConnected ? "unavailable" : "loading");
        }
        return;
      }
      if (refused) {
        setSettingsStatus("unavailable");
        return;
      }
      setSettingsStatus(latest !== null ? "live" : "loading");
    };

    const stopSettings = client.watchSettings((next) => {
      if (!active) return;
      if (next !== null) {
        if (inWatchInit && client.getSnapshot().connection !== "open") {
          latest = null;
        } else {
          refused = false;
          latest = next;
          setHostSettings(next);
          const resolvedCursor = resolveComputerUseCursorSettings(next);
          updateAgentCursorSettings({
            showAgentCursor: resolvedCursor.showAgentCursor,
            nameLabel: resolvedCursor.cursorNameLabel,
            windowBorder: resolvedCursor.cursorWindowBorder,
            reduceMotion: "system",
          });
          setToggleError(null);
        }
      } else if (!inWatchInit) {
        refused = true;
        latest = null;
        setHostSettings(null);
      }
      syncStatus();
    });
    inWatchInit = false;

    const stopConn = client.subscribe(syncStatus);
    const stopCapability = client.watchPermissionsCapability(setPermissionsCapability);
    syncStatus();

    return () => {
      active = false;
      saveSeqRef.current += 1;
      pollEpochRef.current += 1;
      activeGuideRef.current = null;
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = null;
      }
      stopCapability();
      stopConn();
      stopSettings();
    };
  }, [client]);

  // oxlint-disable-next-line goat/react-effect-budget -- Polls host computer-use permissions only while mounted, visible, and focused or watching an active guide.
  useEffect(() => {
    let disposed = false;
    let inFlight = false;
    if (!permissionsCapability) {
      permissionsRef.current = null;
      activeGuideRef.current = null;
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
            permissionsRef.current = result;
            setPermissions(result);
            setPermissionsError(null);
            closeActiveGuideIfGranted(activeGuideRef, result, (closedPane) =>
              setOpenedGuidePane((current) => (current === closedPane ? null : current)),
            );
          }
        })
        .catch(() => {
          if (!disposed) {
            permissionsRef.current = null;
            setPermissions(null);
            setPermissionsError("Could not check computer-use permissions. Try again.");
          }
        })
        .finally(() => {
          inFlight = false;
          if (!disposed) setCheckingNow(false);
        });
    };
    const stop = watchVisiblePermissions(refresh, window, document, () => isActiveGuideWatching(activeGuideRef));
    return () => {
      disposed = true;
      stop();
    };
  }, [client, permissionsCapability, reloadNonce]);

  const desktopBridge = typeof window !== "undefined" ? window.goat2Desktop : undefined;
  const isLocalMacDesktop = desktopBridge?.platform === "darwin";
  const platform = resolveComputerUsePlatform(desktopBridge?.platform, permissions?.platform);
  const isMac = platform === "macos";

  const canToggle = settingsStatus === "live";
  const serverEnabled = hostSettings?.computerUseEnabled ?? permissions?.enabled ?? true;
  const effectiveEnabled = pendingEnabled ?? serverEnabled;

  const helper = deriveComputerUseHelperStatus(permissions, {
    capability: permissionsCapability,
    enabled: effectiveEnabled,
  });
  const checkedAtLabel = formatCheckedAt(helper.checkedAt);
  const canRevealInFinder =
    isLocalMacDesktop &&
    isMac &&
    typeof desktopBridge?.revealInFinder === "function" &&
    isSafeRevealPath(helper.showInFinderPath);
  const canOpenGuide = isLocalMacDesktop && typeof desktopBridge?.openPermissionGuide === "function";
  const canOpenSettings = isLocalMacDesktop && typeof desktopBridge?.openSystemSettings === "function";
  const canCopyPath =
    helper.showInFinderPath !== null &&
    typeof navigator !== "undefined" &&
    typeof navigator.clipboard?.writeText === "function";

  const handleToggle = (next: boolean) => {
    if (!canToggle || toggleSaving) return;
    const seq = saveSeqRef.current + 1;
    saveSeqRef.current = seq;
    setToggleError(null);
    setPendingEnabled(next);
    setToggleSaving(true);
    void client
      .updateSettings({ computerUseEnabled: next })
      .then((result) => {
        if (mountedClientRef.current !== client || saveSeqRef.current !== seq) return;
        if (result.ok) {
          setHostSettings((prev) => (prev ? { ...prev, computerUseEnabled: next } : prev));
          setPendingEnabled(null);
          if (permissionsCapabilityRef.current === true) {
            setReloadNonce((n) => n + 1);
          }
        } else {
          setPendingEnabled(null);
          setToggleError(result.error?.message || "Could not save computer-use setting.");
        }
      })
      .catch((err: unknown) => {
        if (mountedClientRef.current !== client || saveSeqRef.current !== seq) return;
        setPendingEnabled(null);
        setToggleError(err instanceof Error ? err.message : "Could not save computer-use setting.");
      })
      .finally(() => {
        if (mountedClientRef.current !== client || saveSeqRef.current !== seq) return;
        setToggleSaving(false);
      });
  };

  const handleRevealHelper = () => {
    const reveal = desktopBridge?.revealInFinder;
    const targetPath = helper.showInFinderPath;
    if (!reveal || !isSafeRevealPath(targetPath)) return;
    setRevealError(null);
    void reveal(targetPath).catch((err: unknown) => {
      setRevealError(err instanceof Error ? err.message : "Could not reveal helper in Finder.");
    });
  };

  const handleCopyPath = () => {
    const targetPath = helper.showInFinderPath;
    const writeText = typeof navigator !== "undefined" ? navigator.clipboard?.writeText : undefined;
    if (!targetPath || !writeText) return;
    setRevealError(null);
    void writeText
      .call(navigator.clipboard, targetPath)
      .then(() => {
        setCopiedPath(true);
        if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = window.setTimeout(() => {
          setCopiedPath(false);
          copiedTimerRef.current = null;
        }, 2000);
      })
      .catch((err: unknown) => {
        setRevealError(err instanceof Error ? err.message : "Could not copy path to clipboard.");
      });
  };

  const guideTarget = resolvePermissionGuideTarget(permissions);

  const handleOpenGuide = (pane: PermissionPane) => {
    const openGuide = desktopBridge?.openPermissionGuide;
    if (!openGuide) return;
    setActionError(null);
    const wasGranted = isPaneGranted(permissionsRef.current, pane);
    const epoch = pollEpochRef.current;
    const promise = guideTarget ? openGuide(pane, guideTarget) : openGuide(pane);
    void promise
      .then((opened) => {
        if (pollEpochRef.current !== epoch) return;
        if (opened) {
          setOpenedGuidePane(pane);
          if (!wasGranted) {
            activeGuideRef.current = { pane, openedAt: Date.now() };
            closeActiveGuideIfGranted(activeGuideRef, permissionsRef.current, (closedPane) =>
              setOpenedGuidePane((current) => (current === closedPane ? null : current)),
            );
          }
        } else {
          setActionError("Could not open the System Settings guide. Try again.");
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setActionError("Could not open the System Settings guide. Try again.");
      });
  };

  const handleOpenSystemSettings = (pane: PermissionPane) => {
    const openSettings = desktopBridge?.openSystemSettings;
    if (!openSettings) return;
    setActionError(null);
    const wasGranted = isPaneGranted(permissionsRef.current, pane);
    const epoch = pollEpochRef.current;
    const promise = guideTarget ? openSettings(pane, guideTarget) : openSettings(pane);
    void promise
      .then((opened) => {
        if (pollEpochRef.current !== epoch) return;
        if (opened) {
          if (!wasGranted) {
            activeGuideRef.current = { pane, openedAt: Date.now() };
            closeActiveGuideIfGranted(activeGuideRef, permissionsRef.current, (closedPane) =>
              setOpenedGuidePane((current) => (current === closedPane ? null : current)),
            );
          }
        } else {
          setActionError("Could not open System Settings. Try again.");
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setActionError("Could not open System Settings. Try again.");
      });
  };

  const granteeLabel = helper.name ?? "GOAT Computer Use";
  const tips = cuaTroubleshootingTips({
    name: granteeLabel,
    bundleId: helper.bundleId,
    isHelperApp: helper.isHelperApp,
    source: helper.source,
  });
  const revealPathDiffersFromHelper =
    helper.showInFinderPath !== null && helper.showInFinderPath !== helper.helperPath;
  const diagnosticRole = permissions?.state === "driver_unavailable" ? "alert" : "status";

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
          maxWidth: 1180,
          padding: "28px 36px 48px",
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

        {/* Enable Computer Use master toggle card */}
        <section aria-label="Enable Computer Use" data-cua-toggle-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <span style={text(14, INK, 600)}>Enable Computer Use</span>
                {!effectiveEnabled ? <StatusPill label="Disabled" tone="muted" /> : null}
                {toggleSaving ? (
                  <StatusPill label="Saving…" tone="muted" />
                ) : settingsStatus === "loading" ? (
                  <StatusPill label="Loading…" tone="muted" />
                ) : settingsStatus === "unavailable" ? (
                  <StatusPill label="Host offline" tone="muted" />
                ) : null}
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {effectiveEnabled
                  ? "Let agents observe windows and interact with desktop apps you approve on this host."
                  : "Computer use is turned off on this host. Agent requests to inspect or control desktop apps fail closed without touching apps."}
              </p>
            </div>
            <Toggle
              label="Enable Computer Use"
              on={effectiveEnabled}
              disabled={!canToggle || toggleSaving}
              onChange={handleToggle}
            />
          </div>
          {!canToggle ? (
            <p style={{ ...text(12, FAINT), margin: 0 }}>
              {settingsStatus === "loading"
                ? "Waiting for host settings before changing this switch."
                : "Connect to the GOAT host to change this setting."}
            </p>
          ) : null}
          {toggleError ? (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {toggleError}
            </p>
          ) : null}
        </section>

        {/* Cursor settings card (Show agent cursor, Name label, Window border, Reduce motion) */}
        <ComputerUseCursorSettingsCard
          hostSettings={hostSettings}
          settingsStatus={settingsStatus}
          onSettingsUpdated={setHostSettings}
        />

        {/* Helper App Status Card */}
        <section aria-label="Helper app status" data-cua-helper-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Helper app</h2>
                <span
                  data-cua-helper-source={helper.source}
                  style={{
                    backgroundColor: helper.isSharedHelper
                      ? "var(--goat2-banner-info-bg, #F4F7FE)"
                      : "var(--goat2-surface-muted, #F3F3F3)",
                    border: "1px solid var(--goat2-border, #ECECEC)",
                    borderRadius: 999,
                    padding: "2px 9px",
                    ...text(
                      11,
                      helper.isSharedHelper ? "var(--goat2-accent-blue, #0169CC)" : INK,
                      600,
                    ),
                  }}
                >
                  {helper.sourceBadge}
                </span>
                {helper.isSharedHelper ? (
                  <span
                    data-cua-zero-regrant=""
                    style={{
                      backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)",
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      borderRadius: 999,
                      padding: "2px 9px",
                      ...text(11, "var(--goat2-status-ready, #1F9D55)", 600),
                      whiteSpace: "nowrap",
                    }}
                  >
                    Zero re-grant
                  </span>
                ) : null}
                <StatusPill label={helper.healthLabel} tone={helper.healthTone} />
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {helper.name
                  ? helper.isSharedHelper
                    ? `Active helper: ${helper.name}. Reusing signed helper grants without re-granting.`
                    : `Active helper: ${helper.name}`
                  : "Waiting for host helper diagnostics."}
              </p>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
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
              {canCopyPath ? (
                <button
                  type="button"
                  data-helper-copy-path=""
                  onClick={handleCopyPath}
                  style={SECONDARY_BUTTON}
                >
                  {copiedPath ? "Copied" : "Copy path"}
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
              gridTemplateColumns: "minmax(115px, auto) 1fr",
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

            {helper.helperPath ? (
              <>
                <span style={text(12, FAINT)}>Helper path</span>
                <span
                  data-cua-helper-path=""
                  style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}
                >
                  {helper.helperPath}
                </span>
              </>
            ) : null}

            {revealPathDiffersFromHelper ? (
              <>
                <span style={text(12, FAINT)}>{helper.helperPath ? "Finder path" : "App path"}</span>
                <span
                  data-cua-finder-path=""
                  style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}
                >
                  {helper.showInFinderPath}
                </span>
              </>
            ) : null}

            <span style={text(12, FAINT)}>Status</span>
            <span style={text(12, MUTED)}>
              {helper.statusSummary}
              {checkedAtLabel ? ` · Last checked ${checkedAtLabel}` : ""}
            </span>
          </div>

          {helper.diagnosticReason ? (
            <div
              role={diagnosticRole}
              data-cua-diagnostic-banner=""
              style={{
                backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                border: "1px solid var(--goat2-border-strong, #DADADA)",
                borderRadius: 8,
                padding: "9px 12px",
                display: "flex",
                flexDirection: "column",
                gap: 3,
              }}
            >
              <span
                style={text(
                  12,
                  permissions?.state === "driver_unavailable"
                    ? "var(--goat2-danger, #D83A3A)"
                    : "var(--goat2-status-warn, #C27A0E)",
                  600,
                )}
              >
                Helper diagnostic
              </span>
              <span style={text(12, INK)}>{helper.diagnosticReason}</span>
            </div>
          ) : null}

          {!canRevealInFinder ? (
            <p style={{ ...text(11, FAINT), margin: 0 }}>
              {!isLocalMacDesktop || !isMac
                ? "Show in Finder is available in the GOAT 2 desktop app on macOS."
                : typeof desktopBridge?.revealInFinder !== "function"
                  ? "Show in Finder is available in the GOAT 2 desktop app."
                  : "Show in Finder activates once the host reports a valid helper or app path."}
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
              {helper.helperUnreachable ? (
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  Could not verify macOS permission grants because the helper did not answer.
                </p>
              ) : (
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  Allow both permissions for {granteeLabel} in System Settings → Privacy &amp; Security.
                </p>
              )}
            </div>

            {helper.helperUnreachable ? (
              <div
                role="status"
                data-cua-helper-unreachable-banner=""
                style={{
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  border: "1px solid var(--goat2-border-strong, #DADADA)",
                  borderRadius: 8,
                  padding: "10px 12px",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 3, flex: "1 1 220px", minWidth: 0 }}>
                  <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 600)}>
                    Helper did not answer
                  </span>
                  <span style={text(12, INK)}>
                    The computer use helper did not respond. Existing Accessibility and Screen Recording permissions do
                    not need to be re-granted; retry the check below.
                  </span>
                </div>
                {permissionsCapability === true ? (
                  <button
                    type="button"
                    data-cua-unreachable-retry=""
                    disabled={checkingNow}
                    onClick={() => setReloadNonce((n) => n + 1)}
                    style={{ ...SECONDARY_BUTTON, opacity: checkingNow ? 0.6 : 1, flexShrink: 0 }}
                  >
                    {checkingNow ? "Checking…" : "Check again"}
                  </button>
                ) : null}
              </div>
            ) : null}

            {helper.needsRestart && !helper.helperUnreachable ? (
              <div
                role="status"
                data-cua-restart-banner=""
                style={{
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  border: "1px solid var(--goat2-status-warn, #C27A0E)",
                  borderRadius: 8,
                  padding: "10px 12px",
                  display: "flex",
                  flexDirection: "column",
                  gap: 4,
                }}
              >
                <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 600)}>
                  Restart required to apply permissions
                </span>
                <span style={text(12, INK)}>
                  Direct app mode is active without a separate helper. After turning on Screen &amp; System Audio
                  Recording for {granteeLabel}, quit and reopen {granteeLabel} so macOS applies the grant, then
                  click Check again.
                </span>
              </div>
            ) : null}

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
            {!helper.helperUnreachable && permissions?.nextStep?.trim() ? (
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

            {!helper.helperUnreachable ? (
              <>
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

                {/* Recovery disclosure */}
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
                        {helper.showInFinderPath ? (
                          <p style={{ ...text(12, MUTED), margin: 0 }}>
                            GOAT 2 is checking the copy at{" "}
                            <code style={{ overflowWrap: "anywhere" }}>{helper.showInFinderPath}</code>.
                          </p>
                        ) : null}
                        {helper.bundleId ? (
                          <p style={{ ...text(12, MUTED), margin: 0 }}>
                            {helper.showInFinderPath ? "Its bundle ID is" : "GOAT 2 is checking the app with bundle ID"}{" "}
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
              </>
            ) : null}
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

        {/* Allowed Apps & Revoke */}
        <ComputerUseAllowedAppsCard {...(onOpenThread ? { onOpenThread } : {})} />
      </div>
    </div>
  );
}
