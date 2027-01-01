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
import "./i18n/groups/settings.ts";
import { useAppliedUpdate } from "./desktop/ConfirmUpdateWorkspace.tsx";
import { desktopReleasePageUrl } from "./desktop/desktopUpdates.ts";
import { useRef, useState, type KeyboardEvent } from "react";
import { getWebLocale, useWebLocale, useWebT, webT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";
import { AboutVersionTitle } from "./components/settings/AboutVersionTitle";
import { OpenSourceLicensesPanel } from "./components/settings/OpenSourceLicenses";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { ChevronLeftIcon } from "./components/solar";
import { WorkspacePageContainer } from "./components/WorkspacePageContainer";
import { Button } from "./components/ui/button";
import { Separator } from "./components/ui/separator";
import { Spinner } from "./components/ui/spinner";
import { readGoat2BuildStamp, type Goat2BuildStamp } from "./branding";
import { ProviderUpdatesAction } from "./components/ProviderUpdatesAction.tsx";
import type { AboutUpdateInstallPolicy, AboutUpdateReleaseNote, AboutUpdateStatusProps } from "./surfaces.types.ts";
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
    const when = built.toLocaleString(locale ?? getWebLocale(), { dateStyle: "medium", timeStyle: "short" });
    return webT("settings.about.branchBuilt", { branch: build.branch, when }, locale);
  }
  return webT("settings.about.branchFromSource", { branch: build.branch }, locale);
}

export type AboutUpdateStatusView = AboutUpdateStatusProps;

// v1 SidebarUpdateReleaseNotes.tsx keyReleaseNoteItems: repeated notes keep stable keys.
function keyReleaseNoteItems(items: ReadonlyArray<string>) {
  const occurrences = new Map<string, number>();
  return items.map((item) => {
    const occurrence = occurrences.get(item) ?? 0;
    occurrences.set(item, occurrence + 1);
    return { item, key: JSON.stringify([item, occurrence]) };
  });
}

function UpdateReleaseNotes({
  releaseNotes,
  omittedReleaseCount,
}: {
  readonly releaseNotes: ReadonlyArray<AboutUpdateReleaseNote>;
  readonly omittedReleaseCount: number;
}) {
  const t = useWebT();
  return (
    <div
      role="region"
      aria-label={t("settings.about.releaseNotes.label")}
      className="max-h-80 overflow-y-auto border-t border-border px-4 py-3 sm:px-5"
    >
      {releaseNotes.map((releaseNote, index) => {
        const omittedItemCount = Math.max(0, releaseNote.totalItems - releaseNote.items.length);
        return (
          <div key={releaseNote.version}>
            {index > 0 && <Separator className="my-3" />}
            <section>
              <h3 className="text-foreground text-xs leading-4 font-semibold">
                {index === 0
                  ? t("settings.about.releaseNotes.whatsChanged")
                  : t("settings.about.releaseNotes.changesIn", { version: releaseNote.version })}
              </h3>
              {releaseNote.intro ? (
                <p className="mt-2 break-words text-xs leading-5 text-muted-foreground">{releaseNote.intro}</p>
              ) : null}
              <ul className="mt-2 space-y-1.5 pl-4 text-xs leading-5 text-muted-foreground">
                {keyReleaseNoteItems(releaseNote.items).map(({ item, key }) => (
                  <li className="list-disc break-words" key={key}>
                    {item}
                  </li>
                ))}
              </ul>
              {releaseNote.stats || omittedItemCount > 0 ? (
                <p className="mt-2 text-xs leading-5 text-muted-foreground">
                  {releaseNote.stats ??
                    (omittedItemCount === 1
                      ? t("settings.about.releaseNotes.moreChanges.one")
                      : t("settings.about.releaseNotes.moreChanges.other", { count: omittedItemCount }))}
                </p>
              ) : null}
            </section>
          </div>
        );
      })}
      {omittedReleaseCount > 0 ? (
        <>
          <Separator className="my-3" />
          <p className="text-xs leading-5 text-muted-foreground">
            {omittedReleaseCount === 1
              ? t("settings.about.releaseNotes.earlierReleases.one")
              : t("settings.about.releaseNotes.earlierReleases.other", { count: omittedReleaseCount })}
          </p>
        </>
      ) : null}
    </div>
  );
}

function AppliedReleaseNotes() {
  const applied = useAppliedUpdate((state) => state.info);
  const t = useWebT();
  if (!applied) return null;
  if (applied.releaseNotes.length) return <UpdateReleaseNotes releaseNotes={applied.releaseNotes} omittedReleaseCount={0} />;
  return (
    <a href={desktopReleasePageUrl(applied.targetVersion)} target="_blank" rel="noreferrer noopener"
      className="block px-4 py-2 text-xs underline underline-offset-4 sm:px-5">
      {t("settings.about.releaseNotes.changesIn", { version: applied.targetVersion })}
    </a>
  );
}

export function AboutSettingsScreen({ updateStatus }: { readonly updateStatus?: AboutUpdateStatusView } = {}) {
  const [showLicenses, setShowLicenses] = useState(false);
  const policyButtonRefs = useRef<Array<HTMLButtonElement | null>>([]);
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
      <div className="flex items-center gap-2"><Button
        size="sm"
        variant="outline"
        className="gap-1.5"
        aria-busy={updateStatus.busy || undefined}
        disabled={updateStatus.busy || !updateStatus.onAction}
        onClick={updateStatus.onAction}
      >
        {updateStatus.busy ? <Spinner size="xs" tone="current" /> : null}
        <span>{updateStatus.actionLabel}</span>
      </Button>{updateStatus.onLater ? <Button size="sm" variant="ghost" onClick={updateStatus.onLater}>{t("desktop.updates.laterAction")}</Button> : null}</div>
    ) : undefined;
  const updatesProgress =
    updateStatus?.versionDelta || updateStatus?.downloadPercent !== undefined ? (
      <div className="flex flex-col gap-1.5">
        {updateStatus.versionDelta ? <span className="tabular-nums">{updateStatus.versionDelta}</span> : null}
        {updateStatus.downloadPercent !== undefined ? (
          <div className="flex max-w-sm items-center gap-3">
            <div
              role="progressbar"
              aria-label={t("desktop.updates.downloadingAction")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(updateStatus.downloadPercent)}
              className="h-1 min-w-0 flex-1 overflow-hidden rounded-full bg-muted"
            >
              <div className="h-full rounded-full bg-foreground transition-[width] duration-200" style={{ width: `${updateStatus.downloadPercent}%` }} />
            </div>
            <span className="w-9 text-right tabular-nums">{Math.round(updateStatus.downloadPercent)}%</span>
          </div>
        ) : null}
      </div>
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
            {...(updatesProgress !== undefined ? { status: updatesProgress } : {})}
            {...(updatesControl !== undefined ? { control: updatesControl } : {})}
          />
          {updateStatus?.failureNotice ? (
            <p
              role="alert"
              data-update-failure=""
              className="border-t border-border px-4 py-2 text-xs text-error-foreground [overflow-wrap:anywhere] sm:px-5"
            >
              {updateStatus.failureNotice}
            </p>
          ) : null}
          {updateStatus?.manualDownload || updateStatus?.onOpenUpdateLog ? (
            <div className="flex flex-wrap items-center gap-3 border-t border-border px-4 py-2 text-xs sm:px-5">
              {updateStatus.manualDownload ? (
                <a
                  className="text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground"
                  href={updateStatus.manualDownload.url}
                  target="_blank"
                  rel="noreferrer noopener"
                >
                  {t("common.aboutManualDownload", { version: updateStatus.manualDownload.version })}
                </a>
              ) : null}
              {updateStatus.onOpenUpdateLog ? (
                <button
                  type="button"
                  data-open-update-log=""
                  className="cursor-pointer text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground"
                  onClick={updateStatus.onOpenUpdateLog}
                >
                  {t("settings.about.openUpdateLog")}
                </button>
              ) : null}
            </div>
          ) : null}
          {updateStatus?.releaseNotes && updateStatus.releaseNotes.length > 0 ? (
            <UpdateReleaseNotes
              releaseNotes={updateStatus.releaseNotes}
              omittedReleaseCount={updateStatus.omittedReleaseCount ?? 0}
            />
          ) : <AppliedReleaseNotes />}
          <ProviderUpdatesAction variant="settingsRow" />
          {updateStatus?.installPolicy !== undefined ? (
            <SettingsRow
              id="app-update-install-policy"
              title={t("settings.about.installPolicyTitle")}
              description={t("settings.about.installPolicyDescription")}
              control={
                <div
                  role="radiogroup"
                  aria-label={t("settings.about.installPolicyTitle")}
                  className="goat2-segmented flex-wrap"
                >
                  {INSTALL_POLICY_OPTIONS.map((option, index) => {
                    const selected = updateStatus.installPolicy === option.value;
                    return (
                      <button
                        key={option.value}
                        ref={(node) => {
                          policyButtonRefs.current[index] = node;
                        }}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        tabIndex={selected ? 0 : -1}
                        data-install-policy={option.value}
                        className="goat2-segment"
                        disabled={
                          Boolean(updateStatus.installPolicyDisabled) ||
                          !updateStatus.onInstallPolicyChange
                        }
                        onKeyDown={(event) => handleInstallPolicyKeyDown(event, index)}
                        onClick={() => updateStatus.onInstallPolicyChange?.(option.value)}
                      >
                        {t(option.labelKey)}
                      </button>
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
