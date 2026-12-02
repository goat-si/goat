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
import { useRef, useState, type KeyboardEvent } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { useWebLocale, useWebT, webT, type WebLocale, type WebTranslationKey } from "../../../i18n/index.ts";
import { AboutVersionTitle } from "../../components/settings/AboutVersionTitle";
import { OpenSourceLicensesPanel } from "../../components/settings/OpenSourceLicenses";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { ChevronLeftIcon } from "../../components/solar";
import { WorkspacePageContainer } from "../../components/WorkspacePageContainer";
import { Button } from "../../components/ui/button";
import { readGoat2BuildStamp, type Goat2BuildStamp } from "../branding";
import { ProviderUpdatesAction } from "../components/ProviderUpdatesAction.tsx";
import type { AboutUpdateInstallPolicy, AboutUpdateStatusProps } from "./surfaces.types.ts";
import { FallbackToastProviders } from "./V1AppRootOverlay";

const INSTALL_POLICY_OPTIONS: ReadonlyArray<{
  readonly value: AboutUpdateInstallPolicy;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "restart-when-idle", labelKey: "settings.about.installPolicy.restartWhenIdle" },
  { value: "install-on-quit", labelKey: "settings.about.installPolicy.installOnQuit" },
  { value: "paused", labelKey: "settings.about.installPolicy.paused" },
];

export function buildDescription(build: Goat2BuildStamp | null, locale?: WebLocale): string {
  if (!build) return webT("settings.about.noBuildStamp", undefined, locale);
  const built = build.builtAt ? new Date(build.builtAt) : null;
  if (built && !Number.isNaN(built.getTime())) {
    const dateLocale = locale === "ko" ? "ko-KR" : locale === "en" ? "en-US" : undefined;
    const when = built.toLocaleString(dateLocale, { dateStyle: "medium", timeStyle: "short" });
    return webT("settings.about.branchBuilt", { branch: build.branch, when }, locale);
  }
  return webT("settings.about.branchFromSource", { branch: build.branch }, locale);
}

export type AboutUpdateStatusView = AboutUpdateStatusProps;

export function AboutSettingsScreen({ updateStatus }: { readonly updateStatus?: AboutUpdateStatusView } = {}) {
  const [showLicenses, setShowLicenses] = useState(false);
  const policyButtonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const hostClient = useOptionalHostClient();
  const t = useWebT();
  const locale = useWebLocale();

  const handleInstallPolicyKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const count = INSTALL_POLICY_OPTIONS.length;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = (index + 1) % count;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = (index - 1 + count) % count;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = count - 1;
    }
    if (nextIndex === null) return;
    event.preventDefault();
    const nextOption = INSTALL_POLICY_OPTIONS[nextIndex];
    if (!nextOption) return;
    policyButtonRefs.current[nextIndex]?.focus();
    if (!updateStatus?.installPolicyDisabled) {
      updateStatus?.onInstallPolicyChange?.(nextOption.value);
    }
  };

  if (showLicenses) {
    return (
      <FallbackToastProviders>
        <div className="flex min-h-0 flex-1 flex-col" data-about-view="licenses">
          <WorkspacePageContainer className="pt-0 pb-0">
            <Button className="self-start" size="sm" variant="ghost" onClick={() => setShowLicenses(false)}>
              <ChevronLeftIcon aria-hidden className="size-3.5" />
              {t("settings.about.backToAbout")}
            </Button>
          </WorkspacePageContainer>
          <OpenSourceLicensesPanel />
        </div>
      </FallbackToastProviders>
    );
  }
  const updatesDescription =
    updateStatus?.description ?? t("desktop.updates.disabledDescription");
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
        <SettingsSection id="about" title={t("settings.about.title")}>
          <SettingsRow
            id="app-version"
            title={<AboutVersionTitle />}
            description={buildDescription(readGoat2BuildStamp(), locale)}
          />
          <SettingsRow
            id="app-updates"
            title={t("settings.about.updatesTitle")}
            description={updatesDescription}
            {...(updatesControl !== undefined ? { control: updatesControl } : {})}
          />
          {hostClient !== null ? (
            <SettingsRow
              id="fleet-updates"
              title={t("fleetUpdates.trigger.settingsRowTitle")}
              description={t("fleetUpdates.trigger.settingsRowDescription")}
              control={<ProviderUpdatesAction variant="button" />}
            />
          ) : null}
          {updateStatus?.installPolicy !== undefined ? (
            <SettingsRow
              id="app-update-install-policy"
              title={t("settings.about.installPolicyTitle")}
              description={t("settings.about.installPolicyDescription")}
              control={
                <div
                  role="radiogroup"
                  aria-label={t("settings.about.installPolicyTitle")}
                  className="inline-flex flex-wrap items-center gap-1 rounded-lg border border-border bg-muted/40 p-0.5"
                >
                  {INSTALL_POLICY_OPTIONS.map((option, index) => {
                    const selected = updateStatus.installPolicy === option.value;
                    return (
                      <Button
                        key={option.value}
                        ref={(node) => {
                          policyButtonRefs.current[index] = node;
                        }}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        tabIndex={selected ? 0 : -1}
                        data-install-policy={option.value}
                        size="xs"
                        variant={selected ? "secondary" : "ghost"}
                        disabled={
                          Boolean(updateStatus.installPolicyDisabled) ||
                          !updateStatus.onInstallPolicyChange
                        }
                        onKeyDown={(event) => handleInstallPolicyKeyDown(event, index)}
                        onClick={() => updateStatus.onInstallPolicyChange?.(option.value)}
                      >
                        {t(option.labelKey)}
                      </Button>
                    );
                  })}
                </div>
              }
            />
          ) : null}
          <SettingsRow
            id="icon-credits"
            title={t("settings.about.iconsTitle")}
            description={t("settings.about.iconsDescription")}
            control={
              <Button
                render={<a href="https://creativecommons.org/licenses/by/4.0/" target="_blank" rel="noreferrer noopener" />}
                size="sm"
                variant="outline"
              >
                {t("settings.about.viewLicense")}
              </Button>
            }
          />
          <SettingsRow
            id="open-source-licenses"
            title={t("settings.about.openSourceTitle")}
            description={t("settings.about.openSourceDescription")}
            control={
              <Button size="sm" variant="outline" onClick={() => setShowLicenses(true)}>
                {t("settings.about.viewLicenses")}
              </Button>
            }
          />
        </SettingsSection>
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}
