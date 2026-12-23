// Settings › General: read-only Forge capability status and real navigation links to related settings pages.
import { useForgeCapability } from "../../surfaces.ts";
import {
  V1SettingsButton,
  V1SettingsRow,
  V1SettingsSection,
} from "../../surfaces.settings.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { openHelpDocs, openReportProblem } from "../../help/helpDialogsStore.ts";
import type { SettingsPagePath } from "../settingsSearch.ts";
import { useWebT } from "../../i18n/index.ts";

export interface GeneralRelatedLinksSectionProps {
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
}

export function GeneralRelatedLinksSection({
  onOpenSettings,
}: GeneralRelatedLinksSectionProps = {}) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const forge: boolean | null | undefined = useForgeCapability(client);

  const forgeStatus =
    forge === true
      ? webT("settings.general.related.forgeActive")
      : forge === false
        ? webT("settings.general.related.forgeUnavailable")
        : webT("settings.general.related.forgeChecking");

  return (
    <V1SettingsSection id="related-settings" title={webT("settings.general.related.title")}>
      <V1SettingsRow
        id="pr-watch-status"
        title={webT("settings.general.related.prTitle")}
        description={webT("settings.general.related.prDescription")}
        status={forgeStatus}
      />

      <V1SettingsRow
        id="related-storage"
        title={webT("settings.general.related.storageTitle")}
        description={webT("settings.general.related.storageDescription")}
        control={
          onOpenSettings ? (
            <V1SettingsButton
              onClick={() => onOpenSettings("/settings/storage", "storage-worktrees")}
            >
              {webT("settings.general.related.openStorage")}
            </V1SettingsButton>
          ) : null
        }
      />

      <V1SettingsRow
        id="related-diagnostics"
        title={webT("settings.general.related.diagnosticsTitle")}
        description={webT("settings.general.related.diagnosticsDescription")}
        control={
          onOpenSettings ? (
            <V1SettingsButton onClick={() => onOpenSettings("/settings/developer")}>
              {webT("settings.general.related.openDeveloper")}
            </V1SettingsButton>
          ) : null
        }
      />

      <V1SettingsRow
        id="related-help-docs"
        title={webT("help.docs.dialogTitle")}
        description={webT("help.docs.dialogSubtitle")}
        control={
          <V1SettingsButton onClick={() => openHelpDocs()}>
            {webT("help.docs.openButton")}
          </V1SettingsButton>
        }
      />

      <V1SettingsRow
        id="related-report-problem"
        title={webT("help.report.dialogTitle")}
        description={webT("help.report.dialogSubtitle")}
        control={
          <V1SettingsButton onClick={() => openReportProblem()}>
            {webT("help.report.openButton")}
          </V1SettingsButton>
        }
      />

      <V1SettingsRow
        id="related-updates"
        title={webT("settings.general.related.updatesTitle")}
        description={webT("settings.general.related.updatesDescription")}
        control={
          onOpenSettings ? (
            <V1SettingsButton onClick={() => onOpenSettings("/settings/about")}>
              {webT("settings.general.related.openAbout")}
            </V1SettingsButton>
          ) : null
        }
      />
    </V1SettingsSection>
  );
}
