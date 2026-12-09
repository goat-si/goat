// Settings > Computer use > Remote live access: one Off / View / Control choice for each live surface of the chosen
// machine (devices, desktop, browser; default control). A person's setting: agents never change it (host person-only
// key). The card is keyed on the page's scope generation, so a new machine starts with no pending choice.
import { useRef, useState, type KeyboardEvent } from "react";
import type { HostSettings, LiveAccessMode } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { FAINT, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  CardHeader,
  SEGMENT_TRACK,
  SettingRow,
  StatusPill,
  disabledStyle,
  segmentButtonStyle,
} from "./projects/styles.tsx";
import {
  LIVE_ACCESS_MODES,
  LIVE_ACCESS_SURFACES,
  liveAccessPatch,
  liveAccessSupport,
  resolveRemoteLiveAccess,
  useHomeKnowsLiveAccess,
  type LiveAccessSurface,
} from "./remoteLiveAccess.ts";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";

const SURFACE_KEYS: Readonly<Record<LiveAccessSurface, { readonly label: WebTranslationKey; readonly hint: WebTranslationKey }>> = {
  devices: { label: "settings.computerUse.liveAccess.devices", hint: "settings.computerUse.liveAccess.devicesHint" },
  desktop: { label: "settings.computerUse.liveAccess.desktop", hint: "settings.computerUse.liveAccess.desktopHint" },
  browser: { label: "settings.computerUse.liveAccess.browser", hint: "settings.computerUse.liveAccess.browserHint" },
};

const MODE_KEYS: Readonly<Record<LiveAccessMode, WebTranslationKey>> = {
  off: "settings.computerUse.liveAccess.off",
  view: "settings.computerUse.liveAccess.view",
  control: "settings.computerUse.liveAccess.control",
};

export interface RemoteLiveAccessCardProps {
  readonly hostSettings: HostSettings | null;
  readonly settingsStatus: "loading" | "live" | "unavailable";
  readonly unavailableReason: string | null;
  readonly isRemoteScope: boolean;
  readonly isAllEnvironments: boolean;
  /** The machine the levels shown belong to. */
  readonly machineLabel: string;
  /** The page's scope generation when this card rendered, and a read of the page's current one: a save that
   * answers after the scope moved on must not touch the new machine's settings. */
  readonly scopeGeneration: number;
  readonly currentScopeGeneration: () => number;
  readonly savePatch: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  /** Applies a saved level to the page's current settings snapshot. */
  readonly onSaved: (apply: (current: HostSettings) => HostSettings) => void;
}

export function RemoteLiveAccessCard({
  hostSettings,
  settingsStatus,
  unavailableReason,
  isRemoteScope,
  isAllEnvironments,
  machineLabel,
  scopeGeneration,
  currentScopeGeneration,
  savePatch,
  onSaved,
}: RemoteLiveAccessCardProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const homeKnows = useHomeKnowsLiveAccess(client);
  const [pending, setPending] = useState<{ readonly surface: LiveAccessSurface; readonly mode: LiveAccessMode } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refusedOutdated, setRefusedOutdated] = useState(false);
  const optionRefs = useRef<Partial<Record<string, HTMLButtonElement | null>>>({});

  const live = settingsStatus === "live" ? hostSettings : null;
  const support = refusedOutdated
    ? "target_outdated"
    : liveAccessSupport({ target: live, home: homeKnows, isRemote: isRemoteScope, isAllEnvironments });
  const values = resolveRemoteLiveAccess(live?.remoteLiveAccess);
  // Saving keeps the radios enabled (focus stays where the arrow keys put it); choose ignores input meanwhile.
  const editable = support === "ready";

  const choose = (surface: LiveAccessSurface, mode: LiveAccessMode) => {
    if (!editable || pending !== null || !live || values[surface] === mode) return;
    const startGeneration = scopeGeneration;
    const stillHere = () => currentScopeGeneration() === startGeneration;
    setPending({ surface, mode });
    setError(null);
    void savePatch(liveAccessPatch(surface, mode))
      .then((outcome) => {
        if (!stillHere()) return;
        if (outcome.ok) {
          onSaved((current) => ({
            ...current,
            remoteLiveAccess: { ...resolveRemoteLiveAccess(current.remoteLiveAccess), [surface]: mode },
          }));
        } else if (outcome.reason === "remote_outdated") {
          setRefusedOutdated(true);
        } else if (!outcome.toastFired) {
          setError(outcome.error || t("settings.computerUse.liveAccess.saveFailed"));
        }
      })
      .catch((err: unknown) => {
        if (!stillHere()) return;
        setError(err instanceof Error && err.message ? err.message : t("settings.computerUse.liveAccess.saveFailed"));
      })
      .finally(() => setPending(null));
  };

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>, surface: LiveAccessSurface, index: number) => {
    if (!editable || pending !== null) return;
    const last = LIVE_ACCESS_MODES.length - 1;
    const next =
      event.key === "ArrowRight" || event.key === "ArrowDown" ? (index === last ? 0 : index + 1)
      : event.key === "ArrowLeft" || event.key === "ArrowUp" ? (index === 0 ? last : index - 1)
      : event.key === "Home" ? 0
      : event.key === "End" ? last
      : null;
    const mode = next === null ? undefined : LIVE_ACCESS_MODES[next];
    if (!mode) return;
    event.preventDefault();
    optionRefs.current[`${surface}:${mode}`]?.focus();
    choose(surface, mode);
  };

  const notice =
    support === "all_environments" ? t("settings.computerUse.liveAccess.allEnvironments")
    : support === "target_outdated" ? t("settings.computerUse.liveAccess.targetOutdated", { machine: machineLabel })
    : support === "home_outdated" ? t("settings.computerUse.liveAccess.homeOutdated", { machine: machineLabel })
    : settingsStatus === "unavailable" ? unavailableReason ?? t("settings.computerUse.connectToChange")
    : support === "loading" ? t("settings.computerUse.waitingForSettings")
    : null;

  return (
    <section id="remote-live-access" aria-label={t("settings.computerUse.liveAccess.title")} data-live-access-card="" data-live-access-support={support} style={CARD_STYLE}>
      <CardHeader
        title={t("settings.computerUse.liveAccess.title")}
        description={t("settings.computerUse.liveAccess.description")}
        {...(pending ? { action: <StatusPill label={t("settings.computerUse.status.saving")} /> } : {})}
      />
      {LIVE_ACCESS_SURFACES.map((surface, rowIndex) => {
        const label = t(SURFACE_KEYS[surface].label);
        // No level is checked until the machine's settings arrive (an unknown policy is not shown as Control).
        const shown = live ? (pending?.surface === surface ? pending.mode : values[surface]) : null;
        return (
          <SettingRow key={surface} first={rowIndex === 0} label={label} description={t(SURFACE_KEYS[surface].hint)}>
            <div role="radiogroup" aria-label={label} data-live-access-surface={surface} style={SEGMENT_TRACK}>
              {LIVE_ACCESS_MODES.map((mode, index) => {
                const selected = shown === mode;
                return (
                  <button
                    key={mode}
                    ref={(el) => {
                      optionRefs.current[`${surface}:${mode}`] = el;
                    }}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    tabIndex={selected || (shown === null && index === 0) ? 0 : -1}
                    disabled={!editable}
                    data-live-access-option={mode}
                    onKeyDown={(event) => onKeyDown(event, surface, index)}
                    onClick={() => choose(surface, mode)}
                    style={{ ...segmentButtonStyle(selected), ...disabledStyle(!editable) }}
                  >
                    {t(MODE_KEYS[mode])}
                  </button>
                );
              })}
            </div>
          </SettingRow>
        );
      })}
      <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.computerUse.liveAccess.legend")}</p>
      {notice ? (
        <p role="status" data-live-access-notice={support} style={{ ...text(12, support === "loading" ? FAINT : MUTED), margin: 0 }}>
          {notice}
        </p>
      ) : null}
      {error ? (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          <HostErrorText message={error} />
        </p>
      ) : null}
    </section>
  );
}
