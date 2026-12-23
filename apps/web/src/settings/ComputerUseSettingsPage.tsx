import { useLatestRef } from "../lib/useLatest.ts";
// Dedicated Settings > Computer use page:
// Wires HostSettings computer-use & cursor options, ComputerUsePermissions helper readiness,
// macOS permission setup guidance, and per-thread Allowed Apps management.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import type { ThreadId } from "@goat2/contracts-rs";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import type { ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import {
  deriveComputerUseHelperStatus,
  formatCheckedAt,
  isSafeRevealPath,
  resolveComputerUsePlatform,
  resolvePermissionGuideTarget,
  type HostSettingsWithCursor,
} from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import {
  allowComputerUsePane,
  canRequestHelperPermission,
  promptGrantedPane,
} from "../host/computerUsePermissionRequest.ts";
import type { PermissionPromptOutcome } from "@goat2/client";
import { useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { syncHostAgentCursorSettings } from "../surfaces.ts";
import { ComputerUseAllowedAppsCard } from "./ComputerUseAllowedAppsCard.tsx";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";
import { ComputerUseInputGuardsCard } from "./ComputerUseInputGuardsCard.tsx";
import {
  ComputerUsePlatformReadinessCard,
  ComputerUseStatusPill,
} from "./ComputerUsePlatformReadinessCard.tsx";
import { ComputerUseRemoteNoticeCard } from "./ComputerUseRemoteNoticeCard.tsx";
import { useComputerUseDriverInstall } from "./useComputerUseDriverInstall.ts";
import { RemoteLiveAccessCard } from "./RemoteLiveAccessCard.tsx";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH } from "./SettingsPageShell.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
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
import { ComputerUseSetupDialog } from "./setup/ComputerUseSetupDialog.tsx";

export { SETTINGS_COMPUTER_USE_PATH };

type PermissionPane = GuidePane;

/** The checklist is long: the alert under it scrolls into view when it appears. */
const showCopyFailure = (el: HTMLElement | null) => el?.scrollIntoView?.({ block: "nearest" });

const CARD_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-well)",
  border: "1px solid var(--border-subtle)",
  borderRadius: 12,
  padding: "18px 20px",
  display: "flex",
  flexDirection: "column",
  gap: 14,
};

const SECONDARY_BUTTON: CSSProperties = {
  backgroundColor: "var(--surface-well)",
  border: "1px solid var(--border-bevel-inner)",
  borderRadius: 8,
  cursor: "pointer",
  padding: "5px 11px",
  ...text(12, INK, 500),
};

export interface ComputerUseSettingsMainProps {
  readonly onOpenBrowser?: () => void;
  readonly onOpenPermissions?: () => void;
  readonly onOpenThread?: (threadId: ThreadId) => void;
}

export function ComputerUseSettingsMain({
  onOpenBrowser,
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
  const [revealError, setRevealError] = useState<string | null>(null);
  const [copiedPath, setCopiedPath] = useState(false);
  const [copiedCommandId, setCopiedCommandId] = useState<string | null>(null);
  const [copyFailedIn, setCopyFailedIn] = useState<"setup" | "checklist" | null>(null);
  const copyAttemptRef = useRef(0);
  const copyPathAttemptRef = useRef(0);
  /** Clears a failed copy and the answer of one still on its way. */
  const dropCopyFailure = () => {
    copyAttemptRef.current += 1;
    setCopyFailedIn(null);
  };
  const [actionError, setActionError] = useState<string | null>(null);
  const [setupOpen, setSetupOpen] = useState(false);
  const [lastPrompt, setLastPrompt] = useState<PermissionPromptOutcome | null>(null);
  const [waitingPane, setWaitingPane] = useState<PermissionPane | null>(null);
  const [busyPane, setBusyPane] = useState<PermissionPane | null>(null);
  const [setupError, setSetupError] = useState<string | null>(null);
  const [helperDetailsOverride, setHelperDetailsOverride] = useState<boolean | null>(null);
  const [prevAutoOpen, setPrevAutoOpen] = useState(false);

  const mountedClientRef = useLatestRef(client);
  const saveSeqRef = useRef(0);
  const permissionsCapabilityRef = useLatestRef(permissionsCapability);
  const permissionsRef = useLatestRef(permissions);
  const activeGuideRef = useRef<ActiveGuideState | null>(null);
  const pollEpochRef = useRef(0);
  const copiedTimerRef = useRef<number | null>(null);
  const copiedCmdTimerRef = useRef<number | null>(null);
  const triggerCheckRef = useRef<((opts: PermissionCheckRequest) => void) | null>(null);

  const {
    liveSettings,
    setLiveSettings,
    status: settingsStatus,
    unavailableReason,
    isRemoteScope,
    isAllEnvironments,
    remoteMachine,
    targetLabel,
    localLabel,
    scopeGeneration,
    savePatch,
  } = useScopedHostSettingsFeed({
    onReset: () => {
      saveSeqRef.current += 1;
      setPendingEnabled(null);
      setToggleSaving(false);
      setToggleError(null);
      // A prompt outcome belongs to the machine it ran on.
      setLastPrompt(null);
      setWaitingPane(null);
      setSetupError(null);
      dropCopyFailure();
    },
    onLiveFrame: (next, liveClient) => {
      if (!isRemoteScopeRef.current) {
        syncHostAgentCursorSettings(liveClient, next);
      }
      setToggleError(null);
    },
  });
  const isRemoteScopeRef = useLatestRef(isRemoteScope);
  // Another machine: its permissions, helper, readiness and threads' allowed apps are read there when this home
  // host forwards them (host_status remoteComputerUse). Granting OS permissions still happens at its own screen.
  const remoteComputerUse = useHostCapability(client, "remoteComputerUse") === true;
  const remoteTarget = isRemoteScope && !isAllEnvironments && remoteComputerUse ? remoteMachine : null;
  const remoteBlocked = isRemoteScope && !remoteTarget;
  const scopeGenRef = useLatestRef(scopeGeneration);
  const hostSettings: HostSettingsWithCursor | null = liveSettings;
  const setHostSettings = (next: HostSettingsWithCursor) => setLiveSettings(next);
  // Install driver (Windows/Linux hosts that report driverState "not_installed"), here or on the machine shown.
  // It never turns computer use on; a fresh check shows the driver once it is in place.
  const driverInstall = useComputerUseDriverInstall({
    client,
    machine: remoteTarget,
    onInstalled: () => triggerCheckRef.current?.({ showBusy: true, force: true }),
    fallbackError: webT("settings.computerUse.driverInstall.failed"),
  });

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
      if (copiedCmdTimerRef.current !== null) {
        window.clearTimeout(copiedCmdTimerRef.current);
        copiedCmdTimerRef.current = null;
      }
      stopCapability();
    };
  }, [client]);

  // oxlint-disable-next-line goat/react-effect-budget -- Polls host computer-use permissions only while mounted, visible, and focused or watching an active guide.
  useEffect(() => {
    if (remoteBlocked || (!remoteTarget && !permissionsCapability)) {
      triggerCheckRef.current = null;
      permissionsRef.current = null;
      activeGuideRef.current = null;
      setPermissions(null);
      setPermissionsError(null);
      setCheckingNow(false);
      return;
    }
    const poller = startComputerUsePermissionPolling({
      sendCommand: (body) => client.command(remoteTarget ? ({ ...body, machine: remoteTarget } as typeof body) : body),
      hasPermissions: () => permissionsRef.current !== null,
      pollWhileUnfocused: () => isActiveGuideWatching(activeGuideRef),
      onBusyChange: setCheckingNow,
      onResult: (result) => {
        permissionsRef.current = result;
        setPermissions(result);
        setPermissionsError(result === null ? webT("settings.computerUse.checkFailed") : null);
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
  }, [client, permissionsCapability, remoteBlocked, remoteTarget?.nodeId]);

  // The desktop bridge acts on this computer only: another machine's helper is never revealed or opened from here.
  const desktopBridge = typeof window !== "undefined" && !isRemoteScope ? window.goat2Desktop : undefined;
  const localDesktopPlatform = resolveComputerUsePlatform(desktopBridge?.platform, undefined);
  const isLocalMacDesktop = desktopBridge?.platform === "darwin";
  const platform = resolveComputerUsePlatform(desktopBridge?.platform, permissions?.platform);
  const isMac = platform === "macos";
  const localHostMatchesDesktop = localDesktopPlatform !== "unknown" && localDesktopPlatform === platform;

  const canToggle = settingsStatus === "live";
  const serverEnabled = hostSettings?.computerUseEnabled ?? permissions?.enabled ?? true;
  const effectiveEnabled = pendingEnabled ?? serverEnabled;

  const helper = deriveComputerUseHelperStatus(permissions, {
    capability: remoteTarget ? true : permissionsCapability,
    enabled: effectiveEnabled,
    platform,
    permissionsError,
  });
  const checkedAtLabel = formatCheckedAt(helper.checkedAt);
  const canRevealInFileManager =
    localHostMatchesDesktop &&
    typeof desktopBridge?.revealInFinder === "function" &&
    isSafeRevealPath(helper.showInFinderPath, platform);
  const canOpenGuide = isLocalMacDesktop && isMac && typeof desktopBridge?.openPermissionGuide === "function";
  const canOpenSettings = isLocalMacDesktop && isMac && typeof desktopBridge?.openSystemSettings === "function";
  const canCopyPath = helper.showInFinderPath !== null;
  const revealButtonLabelKey: WebTranslationKey =
    platform === "windows"
      ? "settings.computerUse.helper.showInExplorer"
      : platform === "linux"
        ? "settings.computerUse.helper.showInFiles"
        : "settings.computerUse.helper.showInFinder";
  const revealButtonAriaKey: WebTranslationKey =
    platform === "windows"
      ? "settings.computerUse.helper.showInExplorerAria"
      : platform === "linux"
        ? "settings.computerUse.helper.showInFilesAria"
        : "settings.computerUse.helper.showInFinderAria";
  const revealNoPathKey: WebTranslationKey =
    platform === "windows"
      ? "settings.computerUse.helper.revealNoPathExplorer"
      : platform === "linux"
        ? "settings.computerUse.helper.revealNoPathFiles"
        : "settings.computerUse.helper.finderNoPath";
  const revealNoBridgeKey: WebTranslationKey =
    platform === "windows"
      ? "settings.computerUse.helper.revealDesktopWindows"
      : platform === "linux"
        ? "settings.computerUse.helper.revealDesktopLinux"
        : "settings.computerUse.helper.finderNoBridge";
  const pageDescriptionKey: WebTranslationKey =
    platform === "macos"
      ? "settings.computerUse.description"
      : platform === "windows"
        ? "settings.computerUse.descriptionWindows"
        : platform === "linux"
          ? "settings.computerUse.descriptionLinux"
          : "settings.computerUse.descriptionGeneric";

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
          // Turning it on with a grant or the driver still missing opens the setup checklist;
          // when everything is ready the switch simply turns on.
          const current = permissionsRef.current;
          if (next && current !== null && current.state !== "ready") setSetupOpen(true);
          if ((!isRemoteScopeRef.current && permissionsCapabilityRef.current === true) || remoteTarget) {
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
    if (!reveal || !localHostMatchesDesktop || !isSafeRevealPath(targetPath, platform)) return;
    setRevealError(null);
    void reveal(targetPath).catch((err: unknown) => {
      setRevealError(
        err instanceof Error
          ? err.message
          : webT(isMac ? "settings.computerUse.revealFailed" : "settings.computerUse.helper.revealFailedGeneric"),
      );
    });
  };

  const handleCopyCommand = (place: "setup" | "checklist", id: string, command: string) => {
    const attempt = ++copyAttemptRef.current;
    setCopiedCommandId(null);
    setCopyFailedIn(null);
    writeClipboardText(command).then(
      () => {
        if (attempt !== copyAttemptRef.current) return;
        setCopiedCommandId(id);
        if (copiedCmdTimerRef.current !== null) window.clearTimeout(copiedCmdTimerRef.current);
        copiedCmdTimerRef.current = window.setTimeout(() => {
          setCopiedCommandId(null);
          copiedCmdTimerRef.current = null;
        }, 2000);
      },
      () => {
        if (attempt === copyAttemptRef.current) setCopyFailedIn(place);
      },
    );
  };

  const handleCopyPath = () => {
    const targetPath = helper.showInFinderPath;
    if (!targetPath) return;
    const attempt = ++copyPathAttemptRef.current;
    setRevealError(null);
    void writeClipboardText(targetPath)
      .then(() => {
        if (attempt !== copyPathAttemptRef.current) return;
        setCopiedPath(true);
        if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = window.setTimeout(() => {
          setCopiedPath(false);
          copiedTimerRef.current = null;
        }, 2000);
      })
      .catch(() => {
        if (attempt === copyPathAttemptRef.current) setRevealError(webT("settings.computerUse.copyFailed"));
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
    // The helper's own macOS prompt comes first: it adds the helper's switch to System Settings.
    if (canRequestHelperPermission(desktopBridge)) {
      handleAllow(pane);
      return;
    }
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

  /** Allow (setup checklist and Open System Settings): the helper's prompt, then the pane if still off. */
  function handleAllow(pane: PermissionPane) {
    if (remoteTarget || busyPane !== null) return;
    setActionError(null);
    setSetupError(null);
    dropCopyFailure();
    setBusyPane(pane);
    const epoch = pollEpochRef.current;
    void allowComputerUsePane(pane, desktopBridge, { via: "settings", fallbackTarget: guideTarget })
      .then(({ outcome, opened }) => {
        if (pollEpochRef.current !== epoch) return;
        if (outcome) setLastPrompt(outcome);
        const granted = promptGrantedPane(outcome, pane);
        if (opened && !granted) {
          setWaitingPane(pane);
          activeGuideRef.current = { pane, openedAt: Date.now() };
        } else if (!opened && !granted && outcome?.outcome !== "no_helper") {
          setSetupError(webT("settings.computerUse.setup.promptFailed", { name: granteeLabel }));
        }
        triggerCheckRef.current?.({ showBusy: false, force: true });
      })
      .finally(() => {
        if (pollEpochRef.current === epoch) setBusyPane(null);
      });
  }
  const canOpenSetup = !remoteBlocked && (remoteTarget !== null || permissionsCapability === true);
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
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          padding: "28px 28px 48px",
          display: "flex",
          flexDirection: "column",
          gap: 18,
        }}
      >
        <header style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 16 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{t("settings.computerUse.title")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>
              {t(pageDescriptionKey)}
            </p>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            {canOpenSetup ? (
              <button
                type="button"
                data-open-cua-setup=""
                onClick={() => setSetupOpen(true)}
                style={{ ...SECONDARY_BUTTON, flexShrink: 0 }}
              >
                {t("settings.computerUse.setup.open")}
              </button>
            ) : null}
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
          </div>
        </header>
        <ComputerUseSetupDialog
          open={setupOpen && canOpenSetup}
          onClose={() => {
            setSetupOpen(false);
            setWaitingPane(null);
            dropCopyFailure();
          }}
          platform={platform}
          permissions={permissions}
          remoteLabel={remoteTarget ? targetLabel : null}
          lastPrompt={lastPrompt}
          waitingPane={waitingPane}
          busyPane={busyPane}
          error={copyFailedIn === "setup" ? t("settings.computerUse.readiness.copyFailed") : setupError}
          onAllow={handleAllow}
          onOpenInputMonitoring={() => {
            void desktopBridge?.openSystemSettings?.("input-monitoring");
          }}
          onCheckAgain={() => {
            // A helper that was missing or silent is asked again on the next Allow.
            setLastPrompt((prev) => (prev?.outcome === "requested" ? prev : null));
            triggerCheckRef.current?.({ showBusy: true, force: true });
          }}
          onOpenGuide={canOpenGuide ? handleOpenGuide : null}
          onCopy={(id, command) => handleCopyCommand("setup", id, command)}
          copiedId={copiedCommandId}
        />
        <SettingsScopeSentence compact />

        {/* Enable Computer Use master toggle card */}
        <section
          id="computer-use-toggle"
          tabIndex={-1}
          aria-label={t("settings.computerUse.enable")}
          data-cua-toggle-card=""
          style={CARD_STYLE}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <span style={text(14, INK, 600)}>{t("settings.computerUse.enable")}</span>
                {!effectiveEnabled ? <ComputerUseStatusPill label={t("settings.computerUse.status.disabled")} tone="muted" /> : null}
                {toggleSaving ? (
                  <ComputerUseStatusPill label={t("settings.computerUse.status.saving")} tone="muted" />
                ) : settingsStatus === "loading" ? (
                  <ComputerUseStatusPill label={t("settings.computerUse.status.loading")} tone="muted" />
                ) : settingsStatus === "unavailable" ? (
                  <ComputerUseStatusPill label={t("settings.computerUse.status.hostOffline")} tone="muted" />
                ) : null}
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {effectiveEnabled
                  ? t("settings.computerUse.enabledDescription")
                  : t("settings.computerUse.disabledDescription")}
              </p>
              <p style={{ ...text(12, FAINT), margin: 0 }}>
                {t("settings.computerUse.safetyNote")}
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
        <div id="computer-use-cursor" tabIndex={-1}>
          <ComputerUseCursorSettingsCard
            hostSettings={hostSettings}
            settingsStatus={settingsStatus}
            unavailableReason={unavailableReason}
            isRemoteScope={isRemoteScope}
            scopeGeneration={scopeGeneration}
            savePatch={savePatch}
            onSettingsUpdated={setHostSettings}
          />
        </div>

        {/* Strict input guards (cuaStrictInputGuards, host default off, opt-in) */}
        <div id="computer-use-input-guards" tabIndex={-1}>
          <ComputerUseInputGuardsCard
            hostSettings={hostSettings}
            settingsStatus={settingsStatus}
            unavailableReason={unavailableReason}
            scopeGeneration={scopeGeneration}
            savePatch={savePatch}
            onPatchSaved={(patch) => setLiveSettings((prev) => (prev ? { ...prev, ...patch } : prev))}
            cardStyle={CARD_STYLE}
          />
        </div>

        {/* Screen capture (enableComputerScreenCapture, host default on; off = accessibility tree only) */}
        <div id="computer-use-screen-capture" tabIndex={-1}>
          <ComputerUseInputGuardsCard
            setting="enableComputerScreenCapture"
            hostSettings={hostSettings}
            settingsStatus={settingsStatus}
            unavailableReason={unavailableReason}
            scopeGeneration={scopeGeneration}
            savePatch={savePatch}
            onPatchSaved={(patch) => setLiveSettings((prev) => (prev ? { ...prev, ...patch } : prev))}
            cardStyle={CARD_STYLE}
          />
        </div>

        {/* Remote live access (devices, desktop, browser: off, view or control); only needs update_settings. */}
        <RemoteLiveAccessCard
          key={scopeGeneration}
          hostSettings={hostSettings}
          settingsStatus={settingsStatus}
          unavailableReason={unavailableReason}
          isRemoteScope={isRemoteScope}
          isAllEnvironments={isAllEnvironments}
          machineLabel={targetLabel}
          scopeGeneration={scopeGeneration}
          currentScopeGeneration={() => scopeGenRef.current}
          savePatch={savePatch}
          onSaved={(apply) => setLiveSettings((current) => (current ? apply(current) : current))}
        />

        {/* Quick cross-link to dedicated Settings > Browser page */}
        {onOpenBrowser ? (
          <section
            aria-label={t("settings.computerUse.browserLinkTitle")}
            data-cua-browser-link-card=""
            style={{ ...CARD_STYLE, flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 16, flexWrap: "wrap" }}
          >
            <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 240px" }}>
              <span style={text(14, INK, 600)}>{t("settings.computerUse.browserLinkTitle")}</span>
              <span style={text(12, MUTED)}>{t("settings.computerUse.browserLinkDescription")}</span>
            </div>
            <button type="button" onClick={onOpenBrowser} style={{ ...SECONDARY_BUTTON, flexShrink: 0 }}>
              {t("settings.computerUse.browserLinkAction")}
            </button>
          </section>
        ) : null}

        {remoteBlocked ? (
          <ComputerUseRemoteNoticeCard targetLabel={targetLabel} />
        ) : (
          <>
        {remoteTarget ? (
          <p data-cua-remote-grant-note="" style={{ ...text(12, MUTED), margin: 0 }}>
            {t("settings.computerUse.remote.grantThere", { target: targetLabel })}
          </p>
        ) : null}
        {isAllEnvironments ? (
          <section
            aria-label={t("settings.computerUse.allEnvironments.title")}
            data-cua-all-envs-local-guidance=""
            style={{
              ...CARD_STYLE,
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              gap: 6,
            }}
          >
            <h2 style={{ ...text(14, INK, 600), margin: 0 }}>
              {t("settings.computerUse.allEnvironments.title")}
            </h2>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {t("settings.computerUse.allEnvironments.body", { machine: localLabel })}
            </p>
          </section>
        ) : null}

        {/* Helper App Status Card */}
        <section aria-label={t("settings.computerUse.helper.aria")} data-cua-helper-card="" style={CARD_STYLE}>
          <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                <h2 style={{ ...text(15, INK, 600), margin: 0 }}>
                  {t(isMac ? "settings.computerUse.helper.title" : "settings.computerUse.helper.titleDriver")}
                </h2>
                <span
                  data-cua-helper-source={helper.source}
                  style={{
                    backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted, #F3F3F3))",
                    border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
                    borderRadius: 999,
                    padding: "2px 9px",
                    ...text(12, helper.isSharedHelper ? INK : MUTED, 500),
                  }}
                >
                  {helper.sourceBadge}
                </span>
                {helper.isSharedHelper ? (
                  <span
                    data-cua-zero-regrant=""
                    style={{
                      backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted, #F3F3F3))",
                      border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
                      borderRadius: 999,
                      padding: "2px 9px",
                      ...text(12, INK, 500),
                      whiteSpace: "nowrap",
                    }}
                  >
                    {t("settings.computerUse.helper.zeroRegrant")}
                  </span>
                ) : null}
                <ComputerUseStatusPill label={helper.healthLabel} tone={helper.healthTone} />
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {helper.name
                  ? helper.isSharedHelper
                    ? t("settings.computerUse.helper.activeShared", { name: helper.name })
                    : t("settings.computerUse.helper.active", { name: helper.name })
                  : helper.driverInstalled
                    ? t("settings.computerUse.helper.driverActive")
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
                aria-label={t(revealButtonAriaKey)}
                disabled={!canRevealInFileManager}
                onClick={handleRevealHelper}
                style={{
                  ...SECONDARY_BUTTON,
                  opacity: canRevealInFileManager ? 1 : 0.5,
                  cursor: canRevealInFileManager ? "pointer" : "default",
                }}
              >
                {t(revealButtonLabelKey)}
              </button>
            </div>
          </div>

          {(() => {
            const autoOpen = Boolean(
              helper.diagnosticReason ||
                permissions?.state === "permission_missing" ||
                permissions?.state === "driver_unavailable" ||
                permissions?.state === "helper_unreachable",
            );
            if (autoOpen !== prevAutoOpen) {
              setPrevAutoOpen(autoOpen);
              if (autoOpen && helperDetailsOverride === false) setHelperDetailsOverride(null);
            }
            const detailsOpen = helperDetailsOverride ?? autoOpen;
            return (
              <div style={{ display: "flex", flexDirection: "column", gap: 8, borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0, flexWrap: "wrap" }}>
                    <span style={text(12, FAINT)}>{t("settings.computerUse.helper.status")}</span>
                    <span style={text(12, MUTED)}>
                      {checkedAtLabel
                        ? t("settings.computerUse.helper.statusLastChecked", { status: helper.statusSummary, time: checkedAtLabel })
                        : helper.statusSummary}
                    </span>
                  </div>
                  <button
                    type="button"
                    data-cua-helper-details-toggle=""
                    aria-expanded={detailsOpen}
                    onClick={() => setHelperDetailsOverride(!detailsOpen)}
                    style={{ all: "unset", boxSizing: "border-box", display: "inline-flex", alignItems: "center", gap: 5, cursor: "pointer", padding: "2px 6px", borderRadius: 6, ...text(12, MUTED, 500) }}
                  >
                    <Chevron open={detailsOpen} />
                    <span>{detailsOpen ? t("codexHooks.modal.hideDetails") : t("settings.machines.details")}</span>
                  </button>
                </div>
                {detailsOpen ? (
                  <div
                    data-cua-helper-details=""
                    style={{ display: "grid", gridTemplateColumns: "minmax(115px, auto) 1fr", rowGap: 6, columnGap: 14, padding: "10px 12px", borderRadius: 8, backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F5F6F8))", border: `1px solid ${LINE}` }}
                  >
                    {isMac ? (
                      <>
                        <span style={text(12, FAINT)}>{t("settings.computerUse.helper.bundleId")}</span>
                        <span style={{ ...text(12, INK), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere", wordBreak: "normal" }}>
                          {helper.bundleId ?? t("settings.computerUse.helper.notReported")}
                        </span>
                      </>
                    ) : (
                      <>
                        <span style={text(12, FAINT)}>{t("settings.computerUse.helper.installMode")}</span>
                        <span style={text(12, INK)}>{helper.sourceBadge}</span>
                        {helper.driverVersion ? (<><span style={text(12, FAINT)}>{t("settings.computerUse.helper.driverVersion")}</span><span style={{ ...text(12, INK), fontFamily: "var(--font-mono, ui-monospace, monospace)" }}>{helper.driverVersion}</span></>) : null}
                        {helper.displayServer ? (<><span style={text(12, FAINT)}>{t("settings.computerUse.helper.displayServer")}</span><span style={{ ...text(12, INK), fontFamily: "var(--font-mono, ui-monospace, monospace)" }}>{helper.displayServer}</span></>) : null}
                      </>
                    )}
                    {helper.helperPath ? (
                      <>
                        <span style={text(12, FAINT)}>{t("settings.computerUse.helper.helperPath")}</span>
                        <span data-cua-helper-path="" style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere", wordBreak: "normal" }}>
                          {helper.helperPath}
                        </span>
                      </>
                    ) : null}
                    {revealPathDiffersFromHelper ? (
                      <>
                        <span style={text(12, FAINT)}>{helper.helperPath ? t("settings.computerUse.helper.finderPath") : t("settings.computerUse.helper.appPath")}</span>
                        <span data-cua-finder-path="" style={{ ...text(12, MUTED), fontFamily: "var(--font-mono, ui-monospace, monospace)", overflowWrap: "anywhere", wordBreak: "normal" }}>
                          {helper.showInFinderPath}
                        </span>
                      </>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })()}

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

          {!canRevealInFileManager ? (
            <p style={{ ...text(12, FAINT), margin: 0 }}>
              {!localHostMatchesDesktop
                ? isMac
                  ? t("settings.computerUse.helper.finderNotMac")
                  : localDesktopPlatform === "unknown" && platform === "windows"
                    ? t("settings.computerUse.helper.revealDesktopWindows")
                    : localDesktopPlatform === "unknown" && platform === "linux"
                      ? t("settings.computerUse.helper.revealDesktopLinux")
                      : t("settings.computerUse.helper.revealLocalOnly")
                : typeof desktopBridge?.revealInFinder !== "function"
                  ? t(revealNoBridgeKey)
                  : t(revealNoPathKey)}
            </p>
          ) : null}
          {revealError ? (
            <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
              {revealError}
            </p>
          ) : null}
        </section>

        {/* macOS Permissions Checklist OR Non-macOS Platform Readiness */}
        <div id="computer-use-permissions" tabIndex={-1}>
          <ComputerUsePlatformReadinessCard
            platform={platform}
            permissions={permissions}
            permissionsCapability={permissionsCapability}
            permissionsError={permissionsError}
            actionError={actionError}
            checkingNow={checkingNow}
            helper={helper}
            granteeLabel={granteeLabel}
            openedGuidePane={openedGuidePane}
            canOpenGuide={canOpenGuide}
            canOpenSettings={canOpenSettings}
            canRevealInFileManager={canRevealInFileManager}
            canCopyClipboard
            copiedCommandId={copiedCommandId}
            cardStyle={CARD_STYLE}
            secondaryButtonStyle={SECONDARY_BUTTON}
            onRetryCheck={() => triggerCheckRef.current?.({ showBusy: true, force: true })}
            onOpenGuide={handleOpenGuide}
            onOpenSystemSettings={handleOpenSystemSettings}
            onRevealHelper={handleRevealHelper}
            onCopyCommand={(id, command) => handleCopyCommand("checklist", id, command)}
            driverInstall={{ phase: driverInstall.phase, targetLabel, onInstall: driverInstall.install }}
          />
          {copyFailedIn === "checklist" ? (
            <p ref={showCopyFailure} role="alert" data-cua-copy-failed="" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: "8px 20px 0" }}>
              {t("settings.computerUse.readiness.copyFailed")}
            </p>
          ) : null}
        </div>

        {/* Allowed Apps & Revoke */}
        <div id="computer-use-allowed-apps" tabIndex={-1}>
          <ComputerUseAllowedAppsCard
            key={remoteTarget?.nodeId ?? "local"}
            {...(onOpenThread ? { onOpenThread } : {})}
            isAllEnvironments={isAllEnvironments}
            localLabel={localLabel}
            machine={remoteTarget}
          />
        </div>
          </>
        )}
      </div>
    </div>
  );
}
