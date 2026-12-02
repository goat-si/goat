// GOAT 2 seam (lane P6-A): Settings › About. Adapted from v1 components/settings/SettingsPanels.tsx @ 916b5ccc1b2:
// the About section (:1336-1380) and the Diagnostics section's "Open source licenses" row (:1404-1416), with the lifted
// AboutVersionTitle.tsx and OpenSourceLicenses.tsx (verbatim). GOAT 2 differences:
// - Version: v1's AboutVersionTitle copies APP_VERSION, which the branding seam answers with the Dev build stamp (12-char
//   goat2 commit, "+dirty"); the description names the branch and build time instead of v1's "Current version of the
//   application." The update button and its install policy / track rows (AboutVersionSection.tsx) wait for the GOAT 2
//   updater (lane P6-H): until then an Updates row says so, with v1's own sentence for a build without updates
//   (AboutVersionSection.tsx "Automatic updates are not available in this build.").
// - Open source licenses: v1 opened its own route (/settings/open-source-licenses); GOAT 2 opens the same panel inside
//   About, with a way back.
// - Not carried: the mobile app and nightly beta rows (no GOAT 2 mobile release yet), the privacy policy row (no GOAT 2
//   policy page yet) and Diagnostics (no GOAT 2 diagnostics page yet).
import { useState } from "react";
import { AboutVersionTitle } from "../../components/settings/AboutVersionTitle";
import { OpenSourceLicensesPanel } from "../../components/settings/OpenSourceLicenses";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { ChevronLeftIcon } from "../../components/solar";
import { WorkspacePageContainer } from "../../components/WorkspacePageContainer";
import { Button } from "../../components/ui/button";
import { readGoat2BuildStamp, type Goat2BuildStamp } from "../branding";
import { FallbackToastProviders } from "./V1AppRootOverlay";

export function buildDescription(build: Goat2BuildStamp | null): string {
  if (!build) return "No build stamp: this page is not running in the GOAT 2 app.";
  const built = build.builtAt ? new Date(build.builtAt) : null;
  const when =
    built && !Number.isNaN(built.getTime())
      ? `built ${built.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}`
      : "running from source";
  return `Branch ${build.branch}, ${when}.`;
}

export interface AboutUpdateStatusView {
  readonly description: string;
  readonly actionLabel: string | null;
  readonly busy: boolean;
  readonly onAction?: () => void;
}

export function AboutSettingsScreen({ updateStatus }: { readonly updateStatus?: AboutUpdateStatusView } = {}) {
  const [showLicenses, setShowLicenses] = useState(false);
  if (showLicenses) {
    return (
      <FallbackToastProviders>
        <div className="flex min-h-0 flex-1 flex-col" data-about-view="licenses">
          <WorkspacePageContainer className="pt-0 pb-0">
            <Button className="self-start" size="sm" variant="ghost" onClick={() => setShowLicenses(false)}>
              <ChevronLeftIcon aria-hidden className="size-3.5" />
              About
            </Button>
          </WorkspacePageContainer>
          <OpenSourceLicensesPanel />
        </div>
      </FallbackToastProviders>
    );
  }
  const updatesDescription =
    updateStatus?.description ??
    "Automatic updates are not available in this build. Install a newer Dev build to update.";
  const updatesControl =
    updateStatus?.actionLabel ? (
      <Button
        size="sm"
        variant="outline"
        disabled={updateStatus.busy || !updateStatus.onAction}
        onClick={updateStatus.onAction}
      >
        {updateStatus.actionLabel}
      </Button>
    ) : undefined;
  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        <SettingsSection id="about" title="About">
          <SettingsRow id="app-version" title={<AboutVersionTitle />} description={buildDescription(readGoat2BuildStamp())} />
          <SettingsRow
            id="app-updates"
            title="Updates"
            description={updatesDescription}
            {...(updatesControl !== undefined ? { control: updatesControl } : {})}
          />
          <SettingsRow
            id="icon-credits"
            title="Icons"
            description="Icons: Solar by 480 Design, CC BY 4.0."
            control={
              <Button
                render={<a href="https://creativecommons.org/licenses/by/4.0/" target="_blank" rel="noreferrer noopener" />}
                size="sm"
                variant="outline"
              >
                View license
              </Button>
            }
          />
          <SettingsRow
            id="open-source-licenses"
            title="Open source licenses"
            description="Notices for dependencies, assets, and optional tools used by GOAT."
            control={
              <Button size="sm" variant="outline" onClick={() => setShowLicenses(true)}>
                View licenses
              </Button>
            }
          />
        </SettingsSection>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
