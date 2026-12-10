import { useState, type CSSProperties, type ReactNode } from "react";
import type { ComputerUsePermissions, PlatformPreflightStatus } from "../host/computerUsePermissions.ts";
import {
  cuaTroubleshootingTips,
  cuaWaitingHint,
  deriveComputerUseGrantStatus,
  derivePlatformReadinessChecklist,
  nonMacPlatformGuidance,
  type ComputerUseHealthTone,
  type ComputerUseHelperStatusView,
  type ComputerUsePlatformKind,
} from "../host/computerUseViewModel.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import type { GuidePane } from "./PermissionsPage.tsx";
import type { DriverInstallPhase } from "./useComputerUseDriverInstall.ts";

const PERMISSION_ROWS: ReadonlyArray<{
  readonly pane: GuidePane;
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
  return (
    <>
      {template.slice(0, at)}
      {node}
      {template.slice(at + marker.length)}
    </>
  );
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

export function ComputerUseStatusPill({
  label,
  tone,
}: {
  readonly label: string;
  readonly tone: ComputerUseHealthTone;
}) {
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

function grantDisplay(
  value: ComputerUsePermissions["accessibility"] | undefined,
  context?: { readonly permissionsError?: string | null; readonly capability?: boolean | null },
): {
  readonly labelKey: WebTranslationKey;
  readonly tone: ComputerUseHealthTone;
} {
  return deriveComputerUseGrantStatus(value, context);
}

function preflightStatusDisplay(status: PlatformPreflightStatus): {
  readonly labelKey: WebTranslationKey;
  readonly tone: ComputerUseHealthTone;
} {
  switch (status) {
    case "ready":
      return { labelKey: "settings.computerUse.readiness.status.ready", tone: "ready" };
    case "action_needed":
      return { labelKey: "settings.computerUse.readiness.status.actionNeeded", tone: "warn" };
    case "waiting":
      return { labelKey: "settings.computerUse.readiness.status.waiting", tone: "muted" };
    case "limited":
      return { labelKey: "settings.computerUse.readiness.status.limited", tone: "warn" };
    case "unavailable":
      return { labelKey: "settings.computerUse.readiness.status.unavailable", tone: "danger" };
  }
}

export interface ComputerUsePlatformReadinessCardProps {
  readonly platform: ComputerUsePlatformKind;
  readonly permissions: ComputerUsePermissions | null;
  readonly permissionsCapability: boolean | null;
  readonly permissionsError: string | null;
  readonly actionError: string | null;
  readonly checkingNow: boolean;
  readonly helper: ComputerUseHelperStatusView;
  readonly granteeLabel: string;
  readonly openedGuidePane: GuidePane | null;
  readonly canOpenGuide: boolean;
  readonly canOpenSettings: boolean;
  readonly canRevealInFileManager: boolean;
  readonly canCopyClipboard: boolean;
  readonly copiedCommandId: string | null;
  readonly cardStyle: CSSProperties;
  readonly secondaryButtonStyle: CSSProperties;
  readonly onRetryCheck: () => void;
  readonly onOpenGuide: (pane: GuidePane) => void;
  readonly onOpenSystemSettings: (pane: GuidePane) => void;
  readonly onRevealHelper: () => void;
  readonly onCopyCommand: (id: string, command: string) => void;
  /** Install driver (Windows and Linux hosts whose answer says `driverState: "not_installed"`). */
  readonly driverInstall?: {
    readonly phase: DriverInstallPhase;
    /** The machine Settings shows, named in the banner. */
    readonly targetLabel: string;
    readonly onInstall: () => void;
  };
}

export function ComputerUsePlatformReadinessCard({
  platform,
  permissions,
  permissionsCapability,
  permissionsError,
  actionError,
  checkingNow,
  helper,
  granteeLabel,
  openedGuidePane,
  canOpenGuide,
  canOpenSettings,
  canRevealInFileManager,
  canCopyClipboard,
  copiedCommandId,
  cardStyle,
  secondaryButtonStyle,
  onRetryCheck,
  onOpenGuide,
  onOpenSystemSettings,
  onRevealHelper,
  onCopyCommand,
  driverInstall,
}: ComputerUsePlatformReadinessCardProps) {
  const t = useWebT();
  const [troubleshootingOpen, setTroubleshootingOpen] = useState(false);

  if (platform === "macos") {
    const tips = cuaTroubleshootingTips({
      name: granteeLabel,
      bundleId: helper.bundleId,
      isHelperApp: helper.isHelperApp,
      source: helper.source,
    });
    return (
      <section aria-label={t("settings.computerUse.mac.title")} data-cua-permissions-card="" style={cardStyle}>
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
                onClick={onRetryCheck}
                style={{ ...secondaryButtonStyle, opacity: checkingNow ? 0.6 : 1, flexShrink: 0 }}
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
                const badge = grantDisplay(rawGrant, {
                  permissionsError,
                  capability: permissionsCapability,
                });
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
                          <ComputerUseStatusPill label={t(badge.labelKey)} tone={badge.tone} />
                        </div>
                        <span style={text(12, MUTED)}>{t(row.descriptionKey)}</span>
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                        <button
                          type="button"
                          aria-label={t("settings.permissions.openGuideAria", { permission: rowTitle })}
                          disabled={!canOpenGuide}
                          onClick={() => onOpenGuide(row.pane)}
                          style={{
                            ...secondaryButtonStyle,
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
                          onClick={() => onOpenSystemSettings(row.pane)}
                          style={{
                            ...secondaryButtonStyle,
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
                  {canRevealInFileManager ? (
                    <div>
                      <button
                        type="button"
                        onClick={onRevealHelper}
                        style={secondaryButtonStyle}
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
    );
  }

  const platformReadiness =
    platform === "windows" || platform === "linux"
      ? derivePlatformReadinessChecklist(platform, permissions)
      : null;
  const installPhase = driverInstall?.phase ?? null;
  // The banner shows while the host says it can install a driver (or one is installing); once the next check
  // reports the driver in place, only the confirmation line stays.
  const showInstall =
    driverInstall !== undefined && !helper.helperUnreachable && (helper.driverInstallable || installPhase?.kind === "installing");
  const installing = installPhase?.kind === "installing";

  return (
    <section aria-label={t("settings.computerUse.platformAria")} data-cua-non-mac="" style={cardStyle}>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <h2 style={{ ...text(15, INK, 600), margin: 0 }}>
          {nonMacPlatformGuidance(platform).title}
        </h2>
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {nonMacPlatformGuidance(platform).detail}
        </p>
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
              {t("settings.computerUse.nonMac.unreachableBody")}
            </span>
          </div>
          {permissionsCapability === true ? (
            <button
              type="button"
              data-cua-unreachable-retry=""
              disabled={checkingNow}
              onClick={onRetryCheck}
              style={{ ...secondaryButtonStyle, opacity: checkingNow ? 0.6 : 1, flexShrink: 0 }}
            >
              {checkingNow ? t("settings.computerUse.helper.checking") : t("settings.computerUse.helper.checkAgain")}
            </button>
          ) : null}
        </div>
      ) : null}

      {permissionsError ? (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          {permissionsError}
        </p>
      ) : null}

      {showInstall && driverInstall ? (
        <div
          role="group"
          aria-label={t("settings.computerUse.driverInstall.title")}
          data-cua-driver-install=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-border-strong, #DADADA)",
            borderRadius: 8,
            padding: "10px 12px",
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 3, flex: "1 1 220px", minWidth: 0 }}>
              <span style={text(12, "var(--goat2-status-warn, #C27A0E)", 600)}>
                {t("settings.computerUse.driverInstall.title")}
              </span>
              <span style={text(12, INK)}>
                {t("settings.computerUse.driverInstall.body", { target: driverInstall.targetLabel })}
              </span>
            </div>
            <button
              type="button"
              data-cua-install-driver=""
              disabled={installing}
              aria-busy={installing}
              onClick={driverInstall.onInstall}
              style={{
                ...secondaryButtonStyle,
                flexShrink: 0,
                opacity: installing ? 0.6 : 1,
              }}
            >
              {installing ? t("settings.computerUse.driverInstall.installing") : t("settings.computerUse.driverInstall.button")}
            </button>
          </div>
          {installPhase?.kind === "failed" ? (
            <div role="alert" data-cua-install-driver-error="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
              <span style={text(12, "var(--goat2-danger, #D83A3A)", 600)}>
                {t("settings.computerUse.driverInstall.failed")}
              </span>
              <span style={text(12, INK)}>
                <HostErrorText message={installPhase.message} />
              </span>
            </div>
          ) : null}
        </div>
      ) : null}

      {installPhase?.kind === "installed" ? (
        <p role="status" data-cua-install-driver-done="" style={{ ...text(12, MUTED), margin: 0 }}>
          {t("settings.computerUse.driverInstall.installed", { version: installPhase.version })}
        </p>
      ) : null}

      {!helper.helperUnreachable && !showInstall && permissions?.nextStep?.trim() ? (
        <div
          role="status"
          data-cua-non-mac-next-step=""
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

      {platformReadiness ? (
        <>
          <div data-cua-platform-checklist={platform} style={{ display: "flex", flexDirection: "column" }}>
            {platformReadiness.items.map((item) => {
              const badge = preflightStatusDisplay(item.status);
              const copyCommand = item.copyCommand;
              return (
                <div
                  key={item.id}
                  data-cua-readiness-item={item.id}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                    padding: "10px 0",
                    borderTop: `1px solid ${LINE}`,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <span style={text(13, INK, 500)}>{item.title}</span>
                    <ComputerUseStatusPill label={t(badge.labelKey)} tone={badge.tone} />
                  </div>
                  <span style={text(12, MUTED)}>{item.detail}</span>
                  {copyCommand ? (
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        flexWrap: "wrap",
                        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                        border: "1px solid var(--goat2-border, #ECECEC)",
                        borderRadius: 6,
                        padding: "6px 10px",
                      }}
                    >
                      <code
                        data-cua-readiness-command={item.id}
                        style={{
                          ...text(11, INK),
                          fontFamily: "var(--font-mono, ui-monospace, monospace)",
                          overflowWrap: "anywhere",
                        }}
                      >
                        {copyCommand}
                      </code>
                      {canCopyClipboard ? (
                        <button
                          type="button"
                          data-cua-copy-command={item.id}
                          onClick={() => onCopyCommand(item.id, copyCommand)}
                          style={{ ...secondaryButtonStyle, flexShrink: 0 }}
                        >
                          {copiedCommandId === item.id
                            ? t("settings.computerUse.readiness.copiedCommand")
                            : t("settings.computerUse.readiness.copyCommand")}
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>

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
              <span>{t("settings.computerUse.readiness.troubleshootingToggle")}</span>
            </button>
            {troubleshootingOpen ? (
              <div
                data-cua-troubleshooting-panel=""
                style={{
                  marginTop: 10,
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  border: "1px solid var(--goat2-border, #ECECEC)",
                  borderRadius: 8,
                  padding: "12px 14px",
                }}
              >
                <ul style={{ margin: 0, paddingLeft: 18, display: "flex", flexDirection: "column", gap: 6 }}>
                  {platformReadiness.tips.map((tip) => (
                    <li key={tip} style={text(12, MUTED)}>
                      {tip}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>
        </>
      ) : null}
    </section>
  );
}
