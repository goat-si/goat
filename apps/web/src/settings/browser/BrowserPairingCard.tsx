// Connects the browser extension by a one-time code, in place of the helper program that ChromeExtensionBridgeCard installs.
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { useChromeBridgeStatus } from "../chromeBridgeStore.ts";
import {
  CARD_STYLE,
  CardHeader,
  DANGER_TEXT,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  SettingRow,
  disabledStyle,
} from "../projects/styles.tsx";
import { useBrowserPairing } from "./browserPairing.ts";

/** The host pairs no more than this. */
const MAX_BROWSERS = 8;

export interface BrowserPairingCardProps {
  readonly remoteMachineId: string | null;
  readonly isAllEnvironments: boolean;
  readonly hostAvailable: boolean;
  readonly scopeGeneration: number;
}

export function BrowserPairingCard({ remoteMachineId, isAllEnvironments, hostAvailable, scopeGeneration }: BrowserPairingCardProps) {
  const t = useWebT();
  const machineId = isAllEnvironments ? null : remoteMachineId;
  const { status, failure, busy, change, code, codeState } = useBrowserPairing(machineId, scopeGeneration, hostAvailable);
  const profiles = useChromeBridgeStatus(machineId, scopeGeneration, hostAvailable).data?.connectedProfiles;
  const when = uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, useWebLocale());

  const enabled = status?.enabled ?? false;
  const disabled = !hostAvailable || busy || status === null;
  const full = (status?.browsers.length ?? 0) >= MAX_BROWSERS;
  const problem =
    failure === null
      ? null
      : failure.code === "local_only"
        ? t("settings.browser.pairing.localOnly")
        : (failure.message ?? t("settings.browser.pairing.unavailable"));

  return (
    <section id="browser-pairing" tabIndex={-1} aria-label={t("settings.browser.pairing.title")} data-browser-pairing-card="" style={CARD_STYLE}>
      <CardHeader title={t("settings.browser.pairing.title")} description={t("settings.browser.pairing.description")} />
      <SettingRow
        first
        label={t("settings.browser.pairing.allow")}
        {...(status === null || status.error !== null
          ? {}
          : { description: enabled ? t("settings.browser.pairing.allowOn", { port: String(status.port) }) : t("settings.browser.pairing.allowOff") })}
      >
        <Toggle
          label={t("settings.browser.pairing.allow")}
          on={enabled}
          disabled={disabled}
          onChange={(on) => void change({ action: on ? "enable" : "disable" })}
        />
      </SettingRow>
      {status !== null && enabled ? (
        <>
          {status.error !== null ? (
            <p role="alert" data-browser-pairing-port-error="" style={{ ...text(12, DANGER_TEXT), margin: 0 }}>
              {t("settings.browser.pairing.portBusy", { port: String(status.port) })}
            </p>
          ) : null}
          <SettingRow
            label={t("settings.browser.pairing.remote")}
            description={
              status.remote.enabled && status.remote.error !== null
                ? t("settings.browser.pairing.remoteUnreachable")
                : t("settings.browser.pairing.remoteDescription")
            }
          >
            <Toggle
              label={t("settings.browser.pairing.remote")}
              on={status.remote.enabled}
              disabled={disabled}
              onChange={(on) => void change({ action: on ? "enableRemote" : "disableRemote" })}
            />
          </SettingRow>
          <div>
            <SettingRow
              label={t("settings.browser.pairing.browsers")}
              {...(full
                ? { description: t("settings.browser.pairing.full") }
                : status.browsers.length === 0
                  ? { description: t("settings.browser.pairing.empty") }
                  : {})}
            >
              <button
                type="button"
                data-browser-pairing-new=""
                disabled={disabled || full}
                onClick={() => void change({ action: "pair" })}
                style={{ ...PRIMARY_BUTTON, ...disabledStyle(disabled || full) }}
              >
                {codeState === "waits" || codeState === "ended"
                  ? t("settings.browser.pairing.newCode")
                  : t("settings.browser.pairing.pair")}
              </button>
            </SettingRow>
            <div role="status" data-browser-pairing-code={codeState ?? ""}>
              {codeState === "waits" ? (
                <div style={{ ...SUBTLE_BOX_STYLE, marginTop: 14 }}>
                  <span style={{ ...text(20, INK, 600), ...MONO_TEXT, letterSpacing: "0.16em", userSelect: "all" }}>{code}</span>
                  <span style={text(12, MUTED)}>{t("settings.browser.pairing.codeHint")}</span>
                </div>
              ) : codeState !== null ? (
                <div style={{ ...SUBTLE_BOX_STYLE, marginTop: 14 }}>
                  <span style={text(12, MUTED)}>
                    {codeState === "paired" ? t("settings.browser.pairing.paired") : t("settings.browser.pairing.codeEnded")}
                  </span>
                </div>
              ) : null}
            </div>
          </div>
          {status.browsers.length > 0 ? (
            <ul
              aria-label={t("settings.browser.pairing.browsers")}
              style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 12 }}
            >
              {status.browsers.map((browser) => {
                const profile = profiles?.find((one) => one.profileKey === browser.profileKey);
                const unnamed = profiles === undefined || profile ? t("settings.browser.pairing.browser") : t("settings.browser.pairing.away");
                const name = profile?.profileLabel || unnamed;
                const paired = t("settings.browser.pairing.pairedAt", { date: when.format(browser.pairedAtMs) });
                return (
                  <li key={browser.id} data-paired-browser={browser.id} style={{ display: "flex", alignItems: "center", gap: 12 }}>
                    <div style={{ flex: "1 1 0%", minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
                      <span style={{ ...text(13, INK, 500), overflowWrap: "anywhere" }}>{name}</span>
                      <span style={text(12, MUTED)}>{paired}</span>
                    </div>
                    <button
                      type="button"
                      aria-label={t("settings.browser.pairing.removeAria", { browser: name, date: when.format(browser.pairedAtMs) })}
                      disabled={disabled}
                      onClick={(event) => {
                        // This button goes with its row.
                        event.currentTarget.closest<HTMLElement>("[data-browser-pairing-card]")?.focus();
                        void change({ action: "remove", id: browser.id });
                      }}
                      style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled) }}
                    >
                      {t("settings.browser.pairing.remove")}
                    </button>
                  </li>
                );
              })}
            </ul>
          ) : null}
        </>
      ) : null}
      {problem !== null ? (
        <p role="alert" data-browser-pairing-problem="" style={{ ...text(12, failure?.code === "local_only" ? MUTED : DANGER_TEXT), margin: 0 }}>
          {problem}
        </p>
      ) : null}
    </section>
  );
}
