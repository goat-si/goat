// Settings -> Browser -> Chrome Extension Bridge card.
// Replaces the legacy static "Built-in" stub with real 3-OS Chromium browser discovery,
// live connected Chrome MV3 profiles, 1-click install/repair, explicit takeover confirmation,
// two-step uninstall, and localized diagnostics over both local and Pen 2 remote machines.
// Zero useEffect hooks and zero manual memoization hooks.
import { useState, type FormEvent } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import {
  CARD_STYLE,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";
import {
  chromeBridgeScopeKey,
  clearChromeBridgeConflict,
  installChromeBridge,
  isValidChromeExtensionId,
  refreshChromeBridge,
  uninstallChromeBridge,
  useChromeBridgeStatus,
  type ChromeBridgeBrowserItem,
  type ChromeBridgeStatusPayload,
} from "./chromeBridgeStore.ts";

export interface ChromeExtensionBridgeCardProps {
  readonly remoteMachineId: string | null;
  readonly isAllEnvironments: boolean;
  readonly hostAvailable: boolean;
  readonly scopeGeneration: number;
}

const DOCTOR_CHECK_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  native_host_wrapper: "settings.browser.bridge.check.wrapper",
  native_messaging_manifests: "settings.browser.bridge.check.manifests",
  ipc_run_dir: "settings.browser.bridge.check.ipcDir",
  host_bridge_daemon: "settings.browser.bridge.check.daemon",
  linux_flatpak_sandbox: "settings.browser.bridge.check.flatpak",
  linux_snap_sandbox: "settings.browser.bridge.check.snap",
  extension_tombstone_policy: "settings.browser.bridge.check.tombstonePolicy",
};

/** Moves keyboard focus to another control of the card before the question holding it is taken down. */
function focusInCard(from: HTMLElement, control: string): void {
  from.closest("[data-chrome-extension-card]")?.querySelector<HTMLElement>(control)?.focus();
}

function shortExtensionId(id: string): string {
  return id.length > 14 ? `${id.slice(0, 6)}…${id.slice(-6)}` : id;
}

function resolveCardSummaryStatus(
  hostAvailable: boolean,
  status: string,
  data: ChromeBridgeStatusPayload | null,
  t: ReturnType<typeof useWebT>,
): { readonly tone: PillTone; readonly label: string } {
  if (!hostAvailable) {
    return { tone: "muted", label: t("settings.computerUse.status.hostOffline") };
  }
  if (status === "loading" || (status === "idle" && !data)) {
    return { tone: "muted", label: t("settings.computerUse.status.loading") };
  }
  if (!data) {
    return { tone: "warn", label: t("settings.browser.bridge.statusUnavailable") };
  }
  if (data.brokerState === "disabled") {
    return { tone: "muted", label: t("settings.browser.bridge.statusDisabled") };
  }
  if (data.connectedProfiles.length > 0) {
    return {
      tone: "ready",
      label: t("settings.browser.bridge.statusConnected", {
        count: data.connectedProfiles.length,
      }),
    };
  }
  const hasMatching = data.browsers.some((b) => b.installed && b.wrapperMatches);
  const hasNeedsRepair = data.browsers.some((b) => b.needsRepair);
  const hasOtherInstall = data.browsers.some((b) => b.ownedByOtherInstall);
  if (hasMatching && !hasNeedsRepair) {
    return { tone: "info", label: t("settings.browser.bridge.statusInstalled") };
  }
  if (hasNeedsRepair) {
    return { tone: "warn", label: t("settings.browser.bridge.statusNeedsRepair") };
  }
  if (hasOtherInstall) {
    return { tone: "warn", label: t("settings.browser.bridge.statusOtherInstall") };
  }
  return { tone: "muted", label: t("settings.browser.bridge.statusNotInstalled") };
}

function browserStatusPill(
  browser: ChromeBridgeBrowserItem,
  t: ReturnType<typeof useWebT>,
): { readonly tone: PillTone; readonly label: string } {
  if (browser.installed && browser.wrapperMatches) {
    return { tone: "ready", label: t("settings.browser.bridge.browserInstalled") };
  }
  if (browser.needsRepair) {
    return { tone: "warn", label: t("settings.browser.bridge.browserNeedsRepair") };
  }
  if (browser.ownedByOtherInstall) {
    return { tone: "warn", label: t("settings.browser.bridge.browserOtherInstall") };
  }
  return { tone: "muted", label: t("settings.browser.bridge.browserNotInstalled") };
}

function doctorTone(status: string): PillTone {
  if (status === "ok") return "ready";
  if (status === "warn") return "warn";
  return "danger";
}

function doctorStatusLabel(status: string, t: ReturnType<typeof useWebT>): string {
  if (status === "ok") return t("settings.browser.bridge.checkStatusOk");
  if (status === "warn") return t("settings.browser.bridge.checkStatusWarn");
  return t("settings.browser.bridge.checkStatusError");
}

function localizedError(
  errorCode: string | null,
  errorMessage: string | null,
  t: ReturnType<typeof useWebT>,
): string | null {
  if (!errorCode && !errorMessage) return null;
  if (errorCode === "extension_id_required") {
    return t("settings.browser.bridge.errorExtensionIdRequired");
  }
  if (errorCode === "invalid_extension_id") {
    return t("settings.browser.bridge.errorInvalidExtensionId");
  }
  if (errorCode === "remote_outdated") {
    return t("settings.browser.bridge.errorRemoteOutdated");
  }
  if (errorCode === "owned_by_other_install") {
    return null;
  }
  return errorMessage ?? t("settings.browser.bridge.statusUnavailable");
}

export function ChromeExtensionBridgeCard({
  remoteMachineId,
  isAllEnvironments,
  hostAvailable,
  scopeGeneration,
}: ChromeExtensionBridgeCardProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const effectiveRemoteId = isAllEnvironments ? null : remoteMachineId;
  const scopeKey = chromeBridgeScopeKey(effectiveRemoteId, scopeGeneration);
  const state = useChromeBridgeStatus(effectiveRemoteId, scopeGeneration, hostAvailable);

  const [detailsOpen, setDetailsOpen] = useState(false);
  const [extEditorOpen, setExtEditorOpen] = useState(false);
  const [extensionIdDraft, setExtensionIdDraft] = useState("");
  const [localValidationError, setLocalValidationError] = useState<string | null>(null);
  /** The scope the uninstall question was asked for: another machine's card never shows or answers it. */
  const [confirmUninstallScope, setConfirmUninstallScope] = useState<string | null>(null);

  const data = state.data;
  const busy = state.busyAction !== null;
  const summary = resolveCardSummaryStatus(hostAvailable, state.status, data, t);

  const ownedInstalled = data?.browsers.filter((b) => b.installed && !b.ownedByOtherInstall) ?? [];
  const ownedInstalledCount = ownedInstalled.length;
  const confirmingUninstall = confirmUninstallScope === scopeKey && ownedInstalledCount > 0;
  // Nothing left to uninstall here, or another scope: drop the question so a later install does not bring it back.
  if (confirmUninstallScope !== null && !confirmingUninstall) setConfirmUninstallScope(null);
  const hasNeedsRepair = data?.browsers.some((b) => b.needsRepair) ?? false;
  const detectedOrInstalled =
    data?.browsers.filter((b) => b.detected || b.installed) ?? [];

  const handleInstallOrRepair = async (takeOver = false) => {
    setLocalValidationError(null);
    setConfirmUninstallScope(null);
    const trimmed = extensionIdDraft.trim();
    if (trimmed.length > 0 && !isValidChromeExtensionId(trimmed)) {
      setLocalValidationError(t("settings.browser.bridge.errorInvalidExtensionId"));
      setExtEditorOpen(true);
      return;
    }
    const result = await installChromeBridge(scopeKey, effectiveRemoteId, {
      ...(trimmed ? { extensionId: trimmed } : {}),
      takeOver,
    });
    if (!result.ok && result.code === "extension_id_required") {
      setExtEditorOpen(true);
    } else if (result.ok) {
      setExtensionIdDraft("");
      setExtEditorOpen(false);
    }
  };

  const handleExtensionIdSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy || !hostAvailable) return;
    void handleInstallOrRepair(false);
  };

  const handleUninstall = () => {
    if (busy || !hostAvailable) return;
    setLocalValidationError(null);
    setConfirmUninstallScope(null);
    void uninstallChromeBridge(scopeKey, effectiveRemoteId);
  };

  const displayError =
    localValidationError ?? localizedError(state.errorCode, state.errorMessage, t);

  const primaryLabel =
    state.busyAction === "install"
      ? t("settings.browser.bridge.actionInstalling")
      : hasNeedsRepair
        ? t("settings.browser.bridge.actionRepair")
        : ownedInstalledCount > 0
          ? t("settings.browser.bridge.actionReinstall")
          : t("settings.browser.bridge.actionInstall");

  return (
    <section
      id="chrome-extension-bridge"
      tabIndex={-1}
      aria-label={t("settings.browser.extensionTitle")}
      data-chrome-extension-card=""
      style={CARD_STYLE}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 260px" }}>
          <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
            <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.browser.extensionTitle")}</h2>
            <StatusPill dot tone={summary.tone} label={summary.label} />
          </div>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "62ch" }}>
            {t("settings.browser.extensionDescription")}
          </p>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <button
            type="button"
            data-chrome-bridge-install=""
            disabled={!hostAvailable || busy || state.status === "loading"}
            onClick={() => void handleInstallOrRepair(false)}
            style={{
              ...PRIMARY_BUTTON,
              ...disabledStyle(!hostAvailable || busy || state.status === "loading"),
            }}
          >
            {primaryLabel}
          </button>
          {ownedInstalledCount > 0 ? (
            <button
              type="button"
              data-chrome-bridge-uninstall=""
              disabled={!hostAvailable || busy}
              onClick={() => {
                clearChromeBridgeConflict(scopeKey);
                setConfirmUninstallScope(scopeKey);
              }}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(!hostAvailable || busy) }}
            >
              {state.busyAction === "uninstall"
                ? t("settings.browser.bridge.actionUninstalling")
                : t("settings.browser.bridge.actionUninstall")}
            </button>
          ) : null}
          <button
            type="button"
            data-chrome-bridge-refresh=""
            disabled={!hostAvailable || busy}
            onClick={() => void refreshChromeBridge(scopeKey, effectiveRemoteId)}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(!hostAvailable || busy) }}
          >
            {t("settings.browser.bridge.actionRefresh")}
          </button>
          <button
            type="button"
            data-settings-disclosure=""
            aria-expanded={detailsOpen}
            onClick={() => setDetailsOpen((open) => !open)}
            style={SECONDARY_BUTTON}
          >
            {detailsOpen
              ? t("settings.browser.extensionHowItWorksHide")
              : t("settings.browser.extensionHowItWorks")}
          </button>
        </div>
      </div>

      {isAllEnvironments ? (
        <p style={{ ...text(12, MUTED), margin: 0 }} data-chrome-bridge-all-env-note="">
          {t("settings.browser.bridge.allEnvironmentsLocalHint")}
        </p>
      ) : null}

      {data?.brokerState === "disabled" ? (
        <p style={{ ...text(12, MUTED), margin: 0 }} data-chrome-bridge-disabled-note="">
          {t("settings.browser.bridge.brokerDisabledNote")}
        </p>
      ) : null}

      {state.conflictBrowsers !== null ? (
        <div
          role="alert"
          data-chrome-bridge-takeover-alert=""
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-status-warn, var(--border-subtle))",
          }}
        >
          <p style={{ ...text(12, INK, 500), margin: 0 }}>
            {t("settings.browser.bridge.takeoverPrompt", {
              browsers: state.conflictBrowsers.join(", "),
            })}
          </p>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-chrome-bridge-takeover-confirm=""
              disabled={busy}
              onClick={() => void handleInstallOrRepair(true)}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
            >
              {t("settings.browser.bridge.actionTakeOver")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => clearChromeBridgeConflict(scopeKey)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {t("settings.browser.bridge.actionCancel")}
            </button>
          </div>
        </div>
      ) : null}

      {confirmingUninstall ? (
        <div
          role="alert"
          data-chrome-bridge-uninstall-alert=""
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-status-warn, var(--border-subtle))",
          }}
        >
          <p style={{ ...text(12, INK, 500), margin: 0 }}>
            {t("browser.bridge.uninstallConfirm", {
              browsers: ownedInstalled.map((b) => b.displayName).join(", "),
            })}
          </p>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-chrome-bridge-uninstall-confirm=""
              disabled={!hostAvailable || busy}
              onClick={(event) => {
                focusInCard(event.currentTarget, "[data-settings-disclosure]");
                handleUninstall();
              }}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(!hostAvailable || busy) }}
            >
              {t("settings.browser.bridge.actionUninstall")}
            </button>
            <button
              type="button"
              data-chrome-bridge-uninstall-cancel=""
              onClick={(event) => {
                focusInCard(event.currentTarget, "[data-chrome-bridge-uninstall]");
                setConfirmUninstallScope(null);
              }}
              style={SECONDARY_BUTTON}
            >
              {t("settings.browser.bridge.actionCancel")}
            </button>
          </div>
        </div>
      ) : null}

      {displayError ? (
        <p role="alert" data-chrome-bridge-error="" style={{ ...text(12, "var(--goat2-status-danger, var(--destructive))"), margin: 0 }}>
          {displayError}
        </p>
      ) : null}

      {/* Connected Chrome MV3 profiles */}
      {data && data.connectedProfiles.length > 0 ? (
        <div style={SUBTLE_BOX_STYLE} data-chrome-bridge-profiles="">
          <div style={{ ...text(12, MUTED, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
            {t("settings.browser.bridge.connectedProfilesTitle")}
          </div>
          {data.connectedProfiles.map((profile) => (
            <div
              key={profile.profileKey}
              data-chrome-bridge-profile-row=""
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                <span style={{ ...text(13, INK, 500) }}>
                  {profile.profileLabel || profile.profileKey}
                </span>
                <span style={{ ...text(12, MUTED) }}>
                  {profile.browserFamily} {profile.chromeVersion} ·{" "}
                  <span style={MONO_TEXT}>{shortExtensionId(profile.extensionId)}</span>
                </span>
              </div>
              <StatusPill
                dot
                tone="ready"
                label={t("settings.browser.bridge.profileTabsCount", {
                  count: profile.attachedTabCount,
                })}
              />
            </div>
          ))}
        </div>
      ) : null}

      {/* Detected & registered Chromium browsers */}
      {data ? (
        <div style={SUBTLE_BOX_STYLE} data-chrome-bridge-browsers="">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <span style={{ ...text(12, MUTED, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>
              {t("settings.browser.bridge.detectedBrowsersTitle")}
            </span>
            <button
              type="button"
              data-chrome-bridge-toggle-ext-id=""
              onClick={() => setExtEditorOpen((open) => !open)}
              style={{
                background: "transparent",
                border: "none",
                padding: 0,
                cursor: "pointer",
                ...text(12, MUTED, 500),
              }}
            >
              {extEditorOpen
                ? t("settings.browser.bridge.extensionIdHide")
                : t("settings.browser.bridge.extensionIdConfigure")}
            </button>
          </div>

          {detectedOrInstalled.length === 0 ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {t("settings.browser.bridge.noBrowsersDetected")}
            </p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {detectedOrInstalled.map((browser) => {
                const pill = browserStatusPill(browser, t);
                return (
                  <div
                    key={browser.browserId}
                    data-chrome-bridge-browser-row={browser.browserId}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      flexWrap: "wrap",
                    }}
                  >
                    <span style={{ ...text(13, INK, 500) }}>{browser.displayName}</span>
                    <StatusPill dot tone={pill.tone} label={pill.label} />
                  </div>
                );
              })}
            </div>
          )}

          {extEditorOpen ? (
            <form
              {...imeForm}
              onSubmit={handleExtensionIdSubmit}
              data-chrome-bridge-ext-id-form=""
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 10,
                marginTop: 4,
              }}
            >
              <label
                htmlFor="chrome-bridge-extension-id"
                style={{ ...text(12, MUTED, 500) }}
              >
                {t("settings.browser.bridge.extensionIdLabel")}
              </label>
              <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                <input
                  id="chrome-bridge-extension-id"
                  type="text"
                  value={extensionIdDraft}
                  onChange={(e) => {
                    setExtensionIdDraft(e.target.value);
                    if (localValidationError) setLocalValidationError(null);
                  }}
                  placeholder={data.defaultExtensionId ?? t("settings.browser.bridge.extensionIdPlaceholder")}
                  spellCheck={false}
                  autoCapitalize="off"
                  autoCorrect="off"
                  style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: "1 1 260px", fontSize: 12 }}
                />
                <button
                  type="submit"
                  disabled={!hostAvailable || busy}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(!hostAvailable || busy) }}
                >
                  {t("settings.browser.bridge.actionApplyExtensionId")}
                </button>
              </div>
            </form>
          ) : null}
        </div>
      ) : null}

      {/* Localized diagnostics & redacted paths disclosure */}
      {detailsOpen ? (
        <div
          data-chrome-extension-details=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            borderTop: "1px solid var(--border-subtle)",
            paddingTop: 12,
          }}
        >
          {data && data.doctorChecks.length > 0 ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {data.doctorChecks.map((check) => {
                const labelKey = DOCTOR_CHECK_LABEL_KEYS[check.id];
                return (
                  <div
                    key={check.id}
                    data-chrome-bridge-doctor-row={check.id}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                    }}
                  >
                    <span style={{ ...text(12, MUTED) }}>
                      {labelKey ? t(labelKey) : check.id}
                    </span>
                    <StatusPill
                      dot
                      tone={doctorTone(check.status)}
                      label={doctorStatusLabel(check.status, t)}
                    />
                  </div>
                );
              })}
            </div>
          ) : null}

          {data ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 4, ...text(12, FAINT) }}>
              <div>
                {t("settings.browser.bridge.hostNameLabel")}:{" "}
                <span style={MONO_TEXT}>{data.hostName}</span> ({data.channel})
              </div>
              <div>
                {t("settings.browser.bridge.wrapperPathLabel")}:{" "}
                <span style={MONO_TEXT}>{data.wrapperPath}</span>
              </div>
            </div>
          ) : (
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {t("settings.browser.bridge.statusUnavailable")}
            </p>
          )}
        </div>
      ) : null}
    </section>
  );
}
