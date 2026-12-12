import { AboutSettingsScreen, V1Boundary } from "../surfaces.ts";
import { useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { isReadyDesktopUpdateStatus, useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";
import {
  checkHostedWebUpdate,
  reloadHostedWeb,
  useHostedVersionStore,
} from "../hosted/hostedVersion.ts";
import { useWebT } from "../i18n/index.ts";
import { SETTINGS_ABOUT_PATH } from "./SettingsMode.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_ABOUT_PATH };

let dismissedReadyVersion: string | null = null;

export function AboutSettingsMain() {
  const [dismissedVersion, setDismissedVersion] = useState(dismissedReadyVersion);
  const tr = useWebT();
  const updates = useDesktopUpdates();
  const hostedOrigin = isHostedBrowserOrigin();
  const hostedVersion = useHostedVersionStore(useShallow((snapshot) => ({
    running: snapshot.running,
    latest: snapshot.latest,
    updateAvailable: snapshot.updateAvailable,
    checking: snapshot.checking,
    error: snapshot.error,
  })));
  useSettingsV1Location(SETTINGS_ABOUT_PATH);

  if (hostedOrigin && hostedVersion.running !== null) {
    const running = hostedVersion.running;
    const description = hostedVersion.checking
      ? tr("hosted.checkingForUpdate")
      : hostedVersion.updateAvailable && hostedVersion.latest
        ? tr("hosted.updateAvailableDescription", { commit: hostedVersion.latest.shortCommit })
        : tr("hosted.upToDateDescription", { channel: running.channel, commit: running.shortCommit });
    return (
      <V1Boundary
        data-settings-page="about"
        style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, paddingBlock: 28 }}
      >
        <AboutSettingsScreen
          updateStatus={{
            description,
            actionLabel: hostedVersion.updateAvailable
              ? tr("hosted.reloadToUpdateAction")
              : tr("hosted.checkForUpdatesAction"),
            busy: hostedVersion.checking,
            onAction: () => {
              if (hostedVersion.updateAvailable) {
                reloadHostedWeb();
              } else {
                void checkHostedWebUpdate();
              }
            },
            ...(hostedVersion.error ? { failureNotice: tr("hosted.updateCheckFailed") } : {}),
          }}
        />
      </V1Boundary>
    );
  }

  const onAction =
    updates.state?.status === "unlinked_bundle_restart_required"
      ? () => {
          void updates.forceQuitAndRelaunch();
        }
      : updates.summary.actionKind === "check"
        ? () => {
            void updates.checkForUpdate();
          }
        : updates.summary.actionKind === "download"
          ? () => {
              void updates.downloadUpdate();
            }
          : updates.summary.actionKind === "install"
            ? () => {
                void updates.installUpdate();
              }
            : undefined;

  const failureNotice = updates.actionError ?? updates.summary.failureNotice;
  const showInstallPolicy = Boolean(
    updates.state !== null && updates.state.enabled && updates.state.status !== "disabled",
  );
  const readyVersion = updates.state?.stagedVersion ?? updates.state?.downloadedVersion ?? null;
  const ready =
    isReadyDesktopUpdateStatus(updates.state?.status) &&
    updates.state?.errorContext !== "install" &&
    updates.summary.actionKind === "install" &&
    readyVersion !== null;
  const dismissed = ready && readyVersion === dismissedVersion;

  return (
    <V1Boundary
      data-settings-page="about"
      style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, paddingBlock: 28 }}
    >
      <AboutSettingsScreen
        updateStatus={{
          description: updates.summary.description,
          // Later only drops the prompt; the install action stays so the staged update can still be applied from here.
          actionLabel: ready && !dismissed ? tr("desktop.updates.restartToUpdateAction") : updates.summary.actionLabel,
          busy: updates.summary.busy,
          ...(onAction !== undefined ? { onAction } : {}),
          ...(ready && !dismissed ? { onLater: () => { dismissedReadyVersion = readyVersion; setDismissedVersion(readyVersion); } } : {}),
          ...(updates.state?.availableVersion ? { versionDelta: `${updates.state.currentVersion} → ${updates.state.availableVersion}` } : {}),
          ...(updates.state?.status === "downloading" && updates.state.downloadPercent !== null ? { downloadPercent: Math.max(0, Math.min(100, updates.state.downloadPercent)) } : {}),
          ...(updates.summary.manualDownload ? { manualDownload: updates.summary.manualDownload } : {}),
          ...(failureNotice ? { failureNotice } : {}),
          ...(updates.summary.canOpenLog ? { onOpenUpdateLog: () => { void updates.openUpdateLog(); } } : {}),
          ...(updates.state !== null && updates.state.releaseNotes.length > 0
            ? { releaseNotes: updates.state.releaseNotes, omittedReleaseCount: updates.state.omittedReleaseCount }
            : {}),
          ...(showInstallPolicy && updates.state !== null
            ? {
                installPolicy: updates.state.installPolicy,
                onInstallPolicyChange: (policy) => {
                  void updates.setInstallPolicy(policy);
                },
              }
            : {}),
        }}
      />
    </V1Boundary>
  );
}
