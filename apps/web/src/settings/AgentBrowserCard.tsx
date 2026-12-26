// Settings > Computer use > Agent browser (Track 6A-2): whether agents may use browser tabs on this machine
// (enableAgentBrowserAccess), which hosts they may never reach (blockedBrowserHosts) and where captures hide secrets
// (browserCaptureRedaction). All are person-only host settings; the host pushes every change to the desktop and headless browsers at once, so open agent tabs follow it.
import { useState } from "react";
import type { HostSettings } from "@goat2/contracts-rs";
import { addBlockedBrowserHost, removeBlockedBrowserHost } from "./blockedBrowserHosts.ts";
import { CaptureRedactionSetting } from "./CaptureRedactionSetting.tsx";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, Toggle, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  CardHeader,
  INPUT_STYLE,
  SECONDARY_BUTTON,
  SettingRow,
  StatusPill,
  disabledStyle,
} from "./projects/styles.tsx";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export interface AgentBrowserCardProps {
  readonly hostSettings: HostSettings | null;
  readonly settingsStatus: "loading" | "live" | "unavailable";
  readonly unavailableReason: string | null;
  /** All environments selected: each machine keeps its own list, so a person picks one machine to change it (v1). */
  readonly isAllEnvironments: boolean;
  /** The page's scope generation when this card rendered, and a read of the current one: a save that answers after
   * the scope moved on must not touch the new machine's settings. */
  readonly scopeGeneration: number;
  readonly currentScopeGeneration: () => number;
  readonly savePatch: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  readonly onSaved: (apply: (current: HostSettings) => HostSettings) => void;
}

type BrowserPatch = Pick<HostSettingsUpdatePatch, "enableAgentBrowserAccess" | "blockedBrowserHosts" | "browserCaptureRedaction">;

export function AgentBrowserCard({
  hostSettings,
  settingsStatus,
  unavailableReason,
  isAllEnvironments,
  scopeGeneration,
  currentScopeGeneration,
  savePatch,
  onSaved,
}: AgentBrowserCardProps) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const [pending, setPending] = useState<BrowserPatch | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const live = settingsStatus === "live" && hostSettings !== null && !isAllEnvironments;
  const access = pending?.enableAgentBrowserAccess ?? hostSettings?.enableAgentBrowserAccess ?? true;
  const hosts = pending?.blockedBrowserHosts ?? hostSettings?.blockedBrowserHosts ?? [];
  const disabled = !live || pending !== null;

  const save = (patch: BrowserPatch, onDone?: () => void) => {
    if (disabled) return;
    setPending(patch);
    setError(null);
    const fail = (message: string | undefined) => {
      if (currentScopeGeneration() !== scopeGeneration) return;
      setPending(null);
      setError(message || t("settings.computerUse.browser.saveFailed"));
    };
    void savePatch(patch)
      .then((outcome) => {
        if (currentScopeGeneration() !== scopeGeneration) return;
        if (!outcome.ok) return fail(outcome.error);
        onSaved((current) => ({ ...current, ...patch }));
        setPending(null);
        onDone?.();
      })
      .catch((err: unknown) => fail(err instanceof Error ? err.message : undefined));
  };

  const add = () => {
    const next = addBlockedBrowserHost(hosts, draft);
    if (next === null) {
      setError(t("settings.computerUse.browser.invalidHost"));
      return;
    }
    if (next === hosts) {
      setDraft("");
      setError(null);
      return;
    }
    save({ blockedBrowserHosts: [...next] }, () => setDraft(""));
  };

  const notice = !live
    ? isAllEnvironments
      ? t("settings.computerUse.browser.allEnvironments")
      : settingsStatus === "unavailable"
      ? unavailableReason ?? t("settings.computerUse.connectToChange")
      : t("settings.computerUse.waitingForSettings")
    : null;

  return (
    <section aria-label={t("settings.computerUse.browser.title")} data-agent-browser-card="" style={CARD_STYLE}>
      <CardHeader
        title={t("settings.computerUse.browser.title")}
        description={t("settings.computerUse.browser.description")}
        {...(pending ? { action: <StatusPill label={t("settings.computerUse.status.saving")} /> } : {})}
      />
      <SettingRow
        first
        label={t("settings.computerUse.browser.access")}
        description={access ? t("settings.computerUse.browser.accessOn") : t("settings.computerUse.browser.accessOff")}
      >
        <Toggle
          label={t("settings.computerUse.browser.access")}
          on={access}
          disabled={disabled}
          onChange={(next) => save({ enableAgentBrowserAccess: next })}
        />
      </SettingRow>
      <div id="agent-browser-blocked" tabIndex={-1} data-agent-browser-blocked="" style={{ display: "flex", flexDirection: "column", gap: 8, borderTop: "1px solid var(--border-subtle, var(--goat2-line, #F0F0F0))", paddingTop: 14 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={text(13, INK, 500)}>{t("settings.computerUse.browser.blockedTitle")}</span>
          <span style={text(12, MUTED)}>{t("settings.computerUse.browser.blockedDescription")}</span>
        </div>
        {hosts.length === 0 ? (
          <p style={{ ...text(12, FAINT), margin: 0 }}>{t("settings.computerUse.browser.blockedEmpty")}</p>
        ) : (
          <ul aria-label={t("settings.computerUse.browser.blockedTitle")} style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 6 }}>
            {hosts.map((host) => (
              <li key={host} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <span style={text(13, INK)}>{host}</span>
                <button
                  type="button"
                  aria-label={t("settings.computerUse.browser.removeAria", { host })}
                  disabled={disabled}
                  onClick={() => save({ blockedBrowserHosts: removeBlockedBrowserHost(hosts, host) })}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled) }}
                >
                  {t("settings.computerUse.browser.remove")}
                </button>
              </li>
            ))}
          </ul>
        )}
        <form {...imeForm}
          style={{ display: "flex", alignItems: "center", gap: 8 }}
          onSubmit={(event) => {
            event.preventDefault();
            add();
          }}
        >
          <input
            aria-label={t("settings.computerUse.browser.hostInput")}
            aria-invalid={error !== null}
            value={draft}
            disabled={disabled}
            placeholder={t("settings.computerUse.browser.hostPlaceholder")}
            onChange={(event) => setDraft(event.target.value)}
            style={{ ...INPUT_STYLE, flex: 1, minWidth: 0, ...disabledStyle(disabled) }}
          />
          <button type="submit" disabled={disabled || draft.trim() === ""} style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled || draft.trim() === "") }}>
            {t("settings.computerUse.browser.add")}
          </button>
        </form>
      </div>
      <CaptureRedactionSetting
        mode={pending?.browserCaptureRedaction ?? hostSettings?.browserCaptureRedaction ?? null}
        unsupported={live && hostSettings?.browserCaptureRedaction === undefined}
        disabled={disabled}
        onChange={(mode) => {
          // The confirmation can outlive the machine it was asked for.
          if (currentScopeGeneration() === scopeGeneration) save({ browserCaptureRedaction: mode });
        }}
      />
      {notice ? <p style={{ ...text(12, FAINT), margin: 0 }}>{notice}</p> : null}
      {error ? (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          <HostErrorText message={error} />
        </p>
      ) : null}
    </section>
  );
}
