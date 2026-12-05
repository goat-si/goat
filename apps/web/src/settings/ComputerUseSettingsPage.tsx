import { HostErrorText } from "../i18n/HostErrorText";
// Dedicated Settings > Computer use page:
// Wires HostSettings computer-use & cursor options, ComputerUsePermissions helper readiness,
// macOS permission setup guidance, and per-thread Allowed Apps management.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { ThreadId } from "@goat2/contracts-rs";
import type { ComputerUsePermissions } from "../host/computerUsePermissions.ts";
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
import { useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { updateAgentCursorSettings } from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { ComputerUseAllowedAppsCard } from "./ComputerUseAllowedAppsCard.tsx";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";
import { ComputerUseRemoteNoticeCard } from "./ComputerUseRemoteNoticeCard.tsx";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import { SettingsScopeSentence } from "./settingsScope.tsx";
import {
  startComputerUsePermissionPolling,
  type PermissionCheckRequest,
} from "./computerUsePermissionPoller.ts";
import {
  closeActiveGuideIfGranted,
  isActiveGuideWatching,
  isPaneGranted,
  permissionsAvailable,
  type ActiveGuideState,
  type GuidePane,
} from "./PermissionsPage.tsx";
import { SETTINGS_COMPUTER_USE_PATH } from "./SettingsMode.tsx";

export { SETTINGS_COMPUTER_USE_PATH };

type PermissionPane = GuidePane;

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
  readonly titleKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
}> = [
  {
    pane: "accessibility",
    field: "accessibility",
    titleKey: "settings.permissions.row.accessibility.title",
    descriptionKey: "settings.permissions.row.accessibility.description",
  },
  {
    pane: "screen-recording",
    field: "screenRecording",
    titleKey: "settings.permissions.row.screenRecording.title",
    descriptionKey: "settings.permissions.row.screenRecording.description",
  },
];

/** Puts a code chip where a catalog template has {name}, so word order stays the translator's. */
function withNode(template: string, name: string, node: ReactNode): ReactNode {
  const marker = "{" + name + "}";
  const at = template.indexOf(marker);
  if (at < 0) return template;
  return <>{template.slice(0, at)}{node}{template.slice(at + marker.length)}</>;
}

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
  readonly labelKey: WebTranslationKey;
  readonly tone: ComputerUseHealthTone;
} {
  if (value === "granted") return { labelKey: "settings.computerUse.grant.allowed", tone: "ready" };
  if (value === "missing") return { labelKey: "settings.computerUse.grant.notAllowed", tone: "warn" };
  return { labelKey: "settings.permissions.grant.unknown", tone: "muted" };
}

export interface ComputerUseSettingsMainProps {
  readonly onOpenPermissions?: () => void;
  readonly onOpenThread?: (threadId: ThreadId) => void;
}

export function ComputerUseSettingsMain({
  onOpenPermissions,
  onOpenThread,
}: ComputerUseSettingsMainProps = {}) {
  const t = useWebT();
  const client = useClient();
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
  const triggerCheckRef = useRef<((opts: PermissionCheckRequest) => void) | null>(null);

  const {
    liveSettings,
    setLiveSettings,
    status: settingsStatus,
    unavailableReason,
    isRemoteScope,
    targetLabel,
    scopeGeneration,
    savePatch,
  } = useScopedHostSettingsFeed({
    onReset: () => {
      saveSeqRef.current += 1;
      setPendingEnabled(null);
      setToggleSaving(false);
      setToggleError(null);
    },
    onLiveFrame: (next) => {
      if (!isRemoteScopeRef.current) {
        const resolvedCursor = resolveComputerUseCursorSettings(next);
        updateAgentCursorSettings({
          showAgentCursor: resolvedCursor.showAgentCursor,
          nameLabel: resolvedCursor.cursorNameLabel,
          windowBorder: resolvedCursor.cursorWindowBorder,
          reduceMotion: "system",
        });
      }
      setToggleError(null);
    },
  });
  const isRemoteScopeRef = useRef(isRemoteScope);
  isRemoteScopeRef.current = isRemoteScope;
  const scopeGenRef = useRef(scopeGeneration);
  scopeGenRef.current = scopeGeneration;
  const hostSettings: HostSettingsWithCursor | null = liveSettings;
  const setHostSettings = (next: HostSettingsWithCursor) => setLiveSettings(next);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to external HostClient permissions capability feed.
  useEffect(() => {
    const stopCapability = client.watchPermissionsCapability(setPermissionsCapability);
    return () => {
      pollEpochRef.current += 1;
      activeGuideRef.current = null;
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = null;
      }
      stopCapability();
    };
  }, [client]);

  // oxlint-disable-next-line goat/react-effect-budget -- Polls host computer-use permissions only while mounted, visible, and focused or watching an active guide.
  useEffect(() => {
    if (!permissionsCapability || isRemoteScope) {
      triggerCheckRef.current = null;
      permissionsRef.current = null;
      activeGuideRef.current = null;
      setPermissions(null);
      setPermissionsError(null);
      setCheckingNow(false);
      return;
    }
    const poller = startComputerUsePermissionPolling({
      sendCommand: (body) => client.command(body),
      hasPermissions: () => permissionsRef.current !== null,
      pollWhileUnfocused: () => isActiveGuideWatching(activeGuideRef),
      onBusyChange: setCheckingNow,
      onResult: (result) => {
        permissionsRef.current = result;
        setPermissions(result);
        setPermissionsError(null);
        closeActiveGuideIfGranted(activeGuideRef, result, (closedPane) =>
          setOpenedGuidePane((current) => (current === closedPane ? null : current)),
        );
      },
      onError: () => {
        permissionsRef.current = null;
        setPermissions(null);
        setPermissionsError(webT("settings.computerUse.checkFailed"));
      },
    });
    triggerCheckRef.current = poller.trigger;
    return () => {
      triggerCheckRef.current = null;
      poller.stop();
    };
  }, [client, permissionsCapability, isRemoteScope]);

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
    const startGen = scopeGenRef.current;
    const seq = saveSeqRef.current + 1;
    saveSeqRef.current = seq;
    setToggleError(null);
    setPendingEnabled(next);
    setToggleSaving(true);
    void savePatch({ computerUseEnabled: next })
      .then((result) => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        if (result.ok) {
          setLiveSettings((prev) => (prev ? { ...prev, computerUseEnabled: next } : prev));
          setPendingEnabled(null);
          if (!isRemoteScopeRef.current && permissionsCapabilityRef.current === true) {
            triggerCheckRef.current?.({ showBusy: false, force: true });
          }
        } else {
          setPendingEnabled(null);
          setToggleError(result.error || webT("settings.computerUse.saveFailed"));
        }
      })
      .catch((err: unknown) => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        setPendingEnabled(null);
        setToggleError(err instanceof Error ? err.message : webT("settings.computerUse.saveFailed"));
      })
      .finally(() => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        setToggleSaving(false);
      });
  };

  const handleRevealHelper = () => {
    const reveal = desktopBridge?.revealInFinder;
    const targetPath = helper.showInFinderPath;
    if (!reveal || !isSafeRevealPath(targetPath)) return;
    setRevealError(null);
    void reveal(targetPath).catch((err: unknown) => {
      setRevealError(err instanceof Error ? err.message : webT("settings.computerUse.revealFailed"));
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
        setRevealError(err instanceof Error ? err.message : webT("settings.computerUse.copyFailed"));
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
          setActionError(webT("settings.computerUse.guideFailed"));
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setActionError(webT("settings.computerUse.guideFailed"));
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
          setActionError(webT("settings.permissions.openSettingsFailed"));
        }
      })
      .catch(() => {
        if (pollEpochRef.current === epoch) setActionError(webT("settings.permissions.openSettingsFailed"));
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
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{t("settings.computerUse.title")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>
              {t("settings.computerUse.description")}
            </p>
          </div>
          {!isRemoteScope && permissionsAvailable() && onOpenPermissions ? (
            <button
              type="button"
              data-open-permissions=""
              onClick={onOpenPermissions}
              style={{ ...SECONDARY_BUTTON, flexShrink: 0 }}
            >
              {t("settings.computerUse.allPermissions")}
            </button>
          ) : null}
        </header>
        <SettingsScopeSentence compact />

        {/* Enable Computer Use master toggle card */}
        <section aria-label={t("settings.computerUse.enable")} data-cua-toggle-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <span style={text(14, INK, 600)}>{t("settings.computerUse.enable")}</span>
                {!effectiveEnabled ? <StatusPill label={t("settings.computerUse.status.disabled")} tone="muted" /> : null}
                {toggleSaving ? (
                  <StatusPill label={t("settings.computerUse.status.saving")} tone="muted" />
                ) : settingsStatus === "loading" ? (
                  <StatusPill label={t("settings.computerUse.status.loading")} tone="muted" />
                ) : settingsStatus === "unavailable" ? (
                  <StatusPill label={t("settings.computerUse.status.hostOffline")} tone="muted" />
                ) : null}
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {effectiveEnabled
                  ? t("settings.computerUse.enabledDescription")
                  : t("settings.computerUse.disabledDescription")}
              </p>
            </div>
            <Toggle
              label={t("settings.computerUse.enable")}
              on={effectiveEnabled}
              disabled={!canToggle || toggleSaving}
              onChange={handleToggle}
            />
          </div>
          {!canToggle ? (
            <p style={{ ...text(12, FAINT), margin: 0 }}>
              {settingsStatus === "loading"
                ? t("settings.computerUse.waitingForSettings")
                : unavailableReason ?? t("settings.computerUse.connectToChange")}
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
          unavailableReason={unavailableReason}
          isRemoteScope={isRemoteScope}
          scopeGeneration={scopeGeneration}
          savePatch={savePatch}
          onSettingsUpdated={setHostSettings}
        />

        {isRemoteScope ? (
          <ComputerUseRemoteNoticeCard targetLabel={targetLabel} />
        ) : (
          <>
        {/* Helper App Status Card */}
        <section aria-label={t("settings.computerUse.helper.aria")} data-cua-helper-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("settings.computerUse.helper.title")}</h2>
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
                    {t("settings.computerUse.helper.zeroRegrant")}
                  </span>
                ) : null}
                <StatusPill label={helper.healthLabel} tone={helper.healthTone} />
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {helper.name
                  ? helper.isSharedHelper
                    ? t("settings.computerUse.helper.activeShared", { name: helper.name })
                    : t("settings.computerUse.helper.active", { name: helper.name })
                  : t("settings.computerUse.helper.waiting")}
              </p>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
              {permissionsCapability === true ? (
                <button
                  type="button"
                  disabled={checkingNow}
                  onClick={() => triggerCheckRef.current?.({ showBusy: true, force: true })}
                  style={{ ...SECONDARY_BUTTON, opacity: checkingNow ? 0.6 : 1 }}
                >
                  {checkingNow ? t("settings.computerUse.helper.checking") : t("settings.computerUse.helper.checkAgain")}
                </button>
              ) : null}
              {canCopyPath ? (
                <button
                  type="button"
                  data-helper-copy-path=""
                  onClick={handleCopyPath}
                  style={SECONDARY_BUTTON}
                >
                  {copiedPath ? t("settings.computerUse.helper.copied") : t("settings.computerUse.helper.copyPath")}
                </button>
              ) : null}
              <button
                type="button"
                data-helper-reveal=""
                aria-label={t("settings.computerUse.helper.showInFinderAria")}
                disabled={!canRevealInFinder}
                onClick={handleRevealHelper}
                style={{
                  ...SECONDARY_BUTTON,
                  opacity: canRevealInFinder ? 1 : 0.5,
                  cursor: canRevealInFinder ? "pointer" : "default",
                }}
              >
                {t("settings.computerUse.helper.showInFinder")}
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
            <span style={text(12, FAINT)}>{t("settings.computerUse.helper.bundleId")}</span>
            <span style={{ ...text(12, INK), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}>
              {helper.bundleId ?? t("settings.computerUse.helper.notReported")}
            </span>

            {helper.helperPath ? (
              <>
                <span style={text(12, FAINT)}>{t("settings.computerUse.helper.helperPath")}</span>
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
                <span style={text(12, FAINT)}>{helper.helperPath ? t("settings.computerUse.helper.finderPath") : t("settings.computerUse.helper.appPath")}</span>
                <span
                  data-cua-finder-path=""
                  style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere" }}
                >
                  {helper.showInFinderPath}
                </span>
              </>
            ) : null}

            <span style={text(12, FAINT)}>{t("settings.computerUse.helper.status")}</span>
            <span style={text(12, MUTED)}>
              {checkedAtLabel
                ? t("settings.computerUse.helper.statusLastChecked", { status: helper.statusSummary, time: checkedAtLabel })
                : helper.statusSummary}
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
                {t("settings.computerUse.helper.diagnostic")}
              </span>
              <span style={text(12, INK)}>{helper.diagnosticReason}</span>
            </div>
          ) : null}

          {!canRevealInFinder ? (
            <p style={{ ...text(11, FAINT), margin: 0 }}>
              {!isLocalMacDesktop || !isMac
                ? t("settings.computerUse.helper.finderNotMac")
                : typeof desktopBridge?.revealInFinder !== "function"
                  ? t("settings.computerUse.helper.finderNoBridge")
                  : t("settings.computerUse.helper.finderNoPath")}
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
          <section aria-label={t("settings.computerUse.mac.title")} data-cua-permissions-card="" style={CARD_STYLE}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("settings.computerUse.mac.title")}</h2>
              {helper.helperUnreachable ? (
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  {t("settings.computerUse.mac.unverified")}
                </p>
              ) : (
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  {t("settings.computerUse.mac.allowBoth", { app: granteeLabel })}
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
                    {t("settings.computerUse.mac.unreachableTitle")}
                  </span>
                  <span style={text(12, INK)}>
                    {t("settings.computerUse.mac.unreachableBody")}
                  </span>
                </div>
                {permissionsCapability === true ? (
                  <button
                    type="button"
                    data-cua-unreachable-retry=""
                    disabled={checkingNow}
                    onClick={() => triggerCheckRef.current?.({ showBusy: true, force: true })}
                    style={{ ...SECONDARY_BUTTON, opacity: checkingNow ? 0.6 : 1, flexShrink: 0 }}
                  >
                    {checkingNow ? t("settings.computerUse.helper.checking") : t("settings.computerUse.helper.checkAgain")}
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
                  {t("settings.computerUse.mac.restartTitle")}
                </span>
                <span style={text(12, INK)}>
                  {t("settings.computerUse.mac.restartBody", { app: granteeLabel })}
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
                <HostErrorText message={actionError} />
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
                    const rowTitle = t(row.titleKey);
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
                              <span style={text(13, INK, 500)}>{rowTitle}</span>
                              <StatusPill label={t(badge.labelKey)} tone={badge.tone} />
                            </div>
                            <span style={text(12, MUTED)}>{t(row.descriptionKey)}</span>
                          </div>
                          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                            <button
                              type="button"
                              aria-label={t("settings.permissions.openGuideAria", { permission: rowTitle })}
                              disabled={!canOpenGuide}
                              onClick={() => handleOpenGuide(row.pane)}
                              style={{
                                ...SECONDARY_BUTTON,
                                opacity: canOpenGuide ? 1 : 0.5,
                                cursor: canOpenGuide ? "pointer" : "default",
                              }}
                            >
                              {t("settings.permissions.openGuide")}
                            </button>
                            <button
                              type="button"
                              aria-label={t("settings.permissions.openSettingsAria", { permission: rowTitle })}
                              disabled={!canOpenSettings}
                              onClick={() => handleOpenSystemSettings(row.pane)}
                              style={{
                                ...SECONDARY_BUTTON,
                                opacity: canOpenSettings ? 1 : 0.5,
                                cursor: canOpenSettings ? "pointer" : "default",
                              }}
                            >
                              {t("settings.permissions.openSettings")}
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
                    {t("settings.computerUse.mac.desktopHint")}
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
                    <span>{t("settings.computerUse.mac.stillNotAllowed")}</span>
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
                            {withNode(
                              t("settings.computerUse.mac.checkingCopyAt"),
                              "path",
                              <code style={{ overflowWrap: "anywhere" }}>{helper.showInFinderPath}</code>,
                            )}
                          </p>
                        ) : null}
                        {helper.bundleId ? (
                          <p style={{ ...text(12, MUTED), margin: 0 }}>
                            {withNode(
                              t(helper.showInFinderPath ? "settings.computerUse.mac.itsBundleId" : "settings.computerUse.mac.checkingBundleId"),
                              "bundleId",
                              <code>{helper.bundleId}</code>,
                            )}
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
                            {t("settings.computerUse.mac.showAppInFinder", { app: granteeLabel })}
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
          <section aria-label={t("settings.computerUse.platformAria")} data-cua-non-mac="" style={CARD_STYLE}>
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
          </>
        )}
      </div>
    </div>
  );
}
