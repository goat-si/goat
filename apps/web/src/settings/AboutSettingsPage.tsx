import { AboutSettingsScreen, V1Boundary } from "@v1/surfaces";
import { useDesktopUpdates } from "../desktop/desktopUpdates.ts";
import { SETTINGS_ABOUT_PATH } from "./SettingsMode.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_ABOUT_PATH };

export function AboutSettingsMain() {
  const updates = useDesktopUpdates();
  useSettingsV1Location(SETTINGS_ABOUT_PATH);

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
          ...(failureNotice ? { failureNotice } : {}),
          ...(updates.summary.canOpenLog ? { onOpenUpdateLog: () => { void updates.openUpdateLog(); } } : {}),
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
