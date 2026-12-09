import { useSyncExternalStore } from "react";
import { AboutSettingsScreen, setV1Location, V1Boundary } from "@v1/surfaces";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { SETTINGS_ABOUT_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

export { SETTINGS_ABOUT_PATH };

export function AboutSettingsMain() {
  const updates = useDesktopUpdates();
  useSyncExternalStore(
    () => {
      setV1Location({ pathname: SETTINGS_ABOUT_PATH });
      return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
    },
    () => null,
  );

  const onAction =
    updates.summary.actionKind === "check"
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

  const showInstallPolicy = Boolean(
    updates.state !== null && updates.state.enabled && updates.state.status !== "disabled",
  );

  return (
    <V1Boundary
      data-settings-page="about"
      style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, minWidth: 0, paddingBlock: 28 }}
    >
      <AboutSettingsScreen
        updateStatus={{
          description: updates.summary.description,
          actionLabel: updates.summary.actionLabel,
          busy: updates.summary.busy,
          ...(onAction !== undefined ? { onAction } : {}),
          ...(updates.summary.manualDownload ? { manualDownload: updates.summary.manualDownload } : {}),
          ...(updates.summary.failureNotice ? { failureNotice: updates.summary.failureNotice } : {}),
          ...(updates.state !== null && updates.state.releaseNotes.length > 0
            ? { releaseNotes: updates.state.releaseNotes, omittedReleaseCount: updates.state.omittedReleaseCount }
            : {}),
          ...(showInstallPolicy && updates.state !== null
            ? {
                installPolicy: updates.state.installPolicy,
                installPolicyDisabled: updates.summary.busy,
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
