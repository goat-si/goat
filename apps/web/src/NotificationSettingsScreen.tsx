// Settings › Notifications screen: 4-way alert style, per-kind sound presets, thread alerts, and bot alerts.
import "./i18n/groups/settings.ts";
import { useState, useSyncExternalStore } from "react";
import {
  clientModeToDeliveryMode,
  deliveryModeToClientMode,
  isNotificationDeliveryMode,
  isNotificationSoundPreset,
  notificationPrefs,
  NOTIFICATION_DELIVERY_MODES,
  NOTIFICATION_SOUND_PRESETS,
  type NotificationDeliveryMode,
  type NotificationSoundKind,
  type NotificationSoundPreset,
} from "./notifications/prefs.ts";
import {
  playPresetNotificationSound,
  unlockPresetNotificationAudio,
} from "./notifications/soundPresets.ts";
import { useWebT, type WebTranslationKey } from "./i18n/index.ts";
import {
  hasDesktopNotifications,
  hasNotificationSound,
  playNotificationSound,
  unlockNotificationAudio,
} from "./threadNotifications";
import { AppAtomRegistryProvider } from "./rpc/atomRegistry";
import {
  getClientSettings,
  updateClientSettings,
  useClientSettings,
} from "./hooks/useSettings";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { Button } from "./components/ui/button";
import { Input } from "./components/ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { ensureNotificationModeSynced } from "./notifications";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { MutedAlertRows } from "./notifications/MutedAlertRows.tsx";
import { SystemNotificationsRow } from "./SystemNotificationsRow.tsx";
import { agentAlertScopeOf, isAgentAlertScope, withAgentAlertScope, type AgentAlertScope } from "@goat2/client";
import type { HostNotificationSettings, QuietHoursSettings, TurnCompleteNotificationMode } from "@goat2/contracts-rs";
import type * as Api from "./surfaces.types.ts";

type Props = import("react").ComponentProps<typeof Api.NotificationSettingsScreen>;
type ThreadAlerts = Props["threadAlerts"];
type BotAlerts = Props["botAlerts"];

const MODE_LABEL_KEYS: Readonly<Record<NotificationDeliveryMode, WebTranslationKey>> = {
  off: "settings.notifications.mode.off",
  notification: "common.notificationsModeNotification",
  sound: "settings.notifications.mode.sound",
  both: "settings.notifications.mode.both",
};

const PRESET_LABEL_KEYS: Readonly<Record<NotificationSoundPreset, WebTranslationKey>> = {
  chime: "settings.notifications.preset.chime",
  subtle: "settings.notifications.preset.subtle",
  bell: "settings.notifications.preset.bell",
  ping: "settings.notifications.preset.ping",
  none: "settings.notifications.preset.none",
};

export function NotificationSettingsScreen(props: Props) {
  ensureNotificationModeSynced();
  const t = useWebT();
  const threadAlertChoices: ReadonlyArray<{ readonly value: ThreadAlerts; readonly label: string }> = [
    { value: "needs_you", label: t("settings.notifications.choice.needsYou") },
    { value: "needs_you_and_results", label: t("settings.notifications.choice.needsYouAndResults") },
  ];

  return (
    <AppAtomRegistryProvider>
      <FallbackToastProviders>
        <SettingsPageContainer>
          <SettingsSection id="behavior" title={t("settings.notifications.sectionTitle")}>
            <AlertStyleRow />
            <SystemNotificationsRow />
            <SoundPresetRow kind="completed" />
            <SoundPresetRow kind="needs-input" />
            <AllowNotificationsRow />
            <TestNotificationRow />
            <MutedAlertRows />
            <SettingsRow
              id="thread-alerts"
              title={t("settings.notifications.threadAlertsTitle")}
              description={t("settings.notifications.threadAlertsDescription")}
              control={
                <Select
                  value={props.threadAlerts}
                  items={threadAlertChoices}
                  onValueChange={(value) => {
                    if (value === "needs_you" || value === "needs_you_and_results") {
                      props.onThreadAlertsChange(value);
                    }
                  }}
                >
                  <SelectTrigger
                    size="sm"
                    className="w-full sm:w-56"
                    aria-label={t("settings.notifications.threadAlertsAria")}
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectPopup align="end" alignItemWithTrigger={false}>
                    {threadAlertChoices.map(({ value, label }) => (
                      <SelectItem key={value} hideIndicator value={value}>
                        {label}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              }
            />
          </SettingsSection>
          <SettingsSection id="goat-bot-alerts" title={t("settings.notifications.botSectionTitle")}>
            <BotAlertRow {...props} />
          </SettingsSection>
          {props.hostNotifications && props.onHostNotificationsChange ? (
            <HostDeliverySection
              value={props.hostNotifications}
              onChange={props.onHostNotificationsChange}
              saving={props.hostNotificationsSaving ?? false}
              status={props.hostNotificationsStatus ?? null}
            />
          ) : null}
        </SettingsPageContainer>
      </FallbackToastProviders>
    </AppAtomRegistryProvider>
  );
}

function AlertStyleRow() {
  const t = useWebT();
  const clientMode = useClientSettings((settings) => settings.notificationMode);
  const mode = clientModeToDeliveryMode(clientMode);
  const [permissionMessage, setPermissionMessage] = useState<WebTranslationKey | null>(null);
  const [requesting, setRequesting] = useState(false);

  const modeChoices: ReadonlyArray<{ readonly value: NotificationDeliveryMode; readonly label: string }> =
    NOTIFICATION_DELIVERY_MODES.map((value) => ({
      value,
      label: t(MODE_LABEL_KEYS[value]),
    }));

  const handleModeChange = async (value: string | null) => {
    if (!isNotificationDeliveryMode(value)) return;
    const nextClientMode = deliveryModeToClientMode(value);
    setPermissionMessage(null);
    if (hasNotificationSound(nextClientMode)) {
      unlockNotificationAudio();
      unlockPresetNotificationAudio();
    }
    if (hasDesktopNotifications(nextClientMode)) {
      if (typeof Notification === "undefined" || !window.isSecureContext) {
        setPermissionMessage("settings.notifications.permissionNeedsHttps");
        return;
      }
      setRequesting(true);
      let permission: NotificationPermission;
      try {
        permission = await Notification.requestPermission();
      } catch {
        setRequesting(false);
        setPermissionMessage("settings.notifications.permissionUnavailable");
        return;
      }
      setRequesting(false);
      if (permission !== "granted") {
        setPermissionMessage("settings.notifications.permissionDenied");
        return;
      }
    }
    const saved = await updateClientSettings({ notificationMode: nextClientMode });
    if (saved) {
      notificationPrefs.setMode(value);
    }
  };

  return (
    <SettingsRow
      id="thread-notifications"
      title={t("settings.notifications.modeTitle")}
      description={t(permissionMessage ?? "settings.notifications.modeDescription")}
      control={
        <Select
          value={mode}
          items={modeChoices}
          disabled={requesting}
          onValueChange={(value) => {
            void handleModeChange(value);
          }}
        >
          <SelectTrigger
            size="sm"
            className="w-full sm:w-56"
            aria-label={t("settings.notifications.modeAria")}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectPopup align="end" alignItemWithTrigger={false}>
            {modeChoices.map(({ value, label }) => (
              <SelectItem key={value} hideIndicator value={value}>
                {label}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>
      }
    />
  );
}

function SoundPresetRow({ kind }: { readonly kind: NotificationSoundKind }) {
  const t = useWebT();
  const clientMode = useClientSettings((settings) => settings.notificationMode);
  const prefs = useSyncExternalStore(
    notificationPrefs.subscribe,
    notificationPrefs.get,
    notificationPrefs.get,
  );
  const soundActive = hasNotificationSound(clientMode);
  const preset = kind === "completed" ? prefs.soundPresets.completed : prefs.soundPresets.needsInput;
  const isCompleted = kind === "completed";

  const presetChoices: ReadonlyArray<{ readonly value: NotificationSoundPreset; readonly label: string }> =
    NOTIFICATION_SOUND_PRESETS.map((value) => ({
      value,
      label: t(PRESET_LABEL_KEYS[value]),
    }));

  return (
    <SettingsRow
      id={isCompleted ? "notification-sound-completed" : "notification-sound-needs-input"}
      className={soundActive ? undefined : "opacity-75"}
      title={t(
        isCompleted
          ? "settings.notifications.soundCompletedTitle"
          : "settings.notifications.soundNeedsInputTitle",
      )}
      description={t(
        isCompleted
          ? "settings.notifications.soundCompletedDescription"
          : "settings.notifications.soundNeedsInputDescription",
      )}
      control={
        <div
          className="flex flex-wrap items-center justify-end gap-2"
          data-sound-preset-kind={kind}
          data-sound-active={soundActive ? "true" : "false"}
        >
          <Select
            value={preset}
            items={presetChoices}
            onValueChange={(value) => {
              if (isNotificationSoundPreset(value)) {
                notificationPrefs.setSoundPreset(kind, value);
              }
            }}
          >
            <SelectTrigger
              size="sm"
              className="w-36"
              aria-label={t(
                isCompleted
                  ? "settings.notifications.soundCompletedAria"
                  : "settings.notifications.soundNeedsInputAria",
              )}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {presetChoices.map(({ value, label }) => (
                <SelectItem key={value} hideIndicator value={value}>
                  {label}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
          <Button
            variant="outline"
            size="sm"
            disabled={preset === "none"}
            data-sound-preview={kind}
            onClick={() => {
              if (preset === "none") return;
              unlockNotificationAudio();
              unlockPresetNotificationAudio();
              void playPresetNotificationSound(
                preset,
                isCompleted ? "completion" : "input",
                () => true,
                playNotificationSound,
                { preferFallbackForDefault: true, deduplicate: false },
              );
            }}
          >
            {t("settings.notifications.previewSound")}
          </Button>
        </div>
      }
    />
  );
}

function subscribeWindowFocus(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener("focus", listener);
  return () => window.removeEventListener("focus", listener);
}

function getNotificationPermission(): NotificationPermission | "unsupported" {
  return typeof Notification === "undefined" ? "unsupported" : Notification.permission;
}

/** Reads Notification.permission fresh on every render and when the window regains focus (system settings change). */
function useNotificationPermission(): NotificationPermission | "unsupported" {
  return useSyncExternalStore(
    subscribeWindowFocus,
    getNotificationPermission,
    () => "unsupported",
  );
}

function BotAlertRow({ botAlerts, onBotAlertsChange, botAlertsStatus, botAlertsSaving }: Props) {
  const t = useWebT();
  const [permissionMessage, setPermissionMessage] = useState<WebTranslationKey | null>(null);
  // With banners on, the Allow notifications row above already asks for the same permission.
  const mode = useClientSettings((settings) => settings.notificationMode);
  const bannersOn = hasDesktopNotifications(mode);
  const permission = useNotificationPermission();

  const botAlertChoices: ReadonlyArray<{ readonly value: BotAlerts; readonly label: string }> = [
    { value: "needs_you", label: t("settings.notifications.choice.needsYou") },
    { value: "needs_you_and_results", label: t("settings.notifications.choice.needsYouAndResults") },
    { value: "off", label: t("settings.notifications.choice.off") },
  ];

  return (
    <SettingsRow
      title={t("settings.notifications.thisComputerTitle")}
      description={t("settings.notifications.thisComputerDescription")}
      status={botAlertsStatus ?? (permissionMessage && t(permissionMessage))}
      control={
        <div className="flex flex-wrap items-center justify-end gap-2">
          {botAlerts !== "off" && !bannersOn && permission !== "granted" && permission !== "unsupported" ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                void Notification.requestPermission().then(
                  (next) => {
                    if (next === "granted") {
                      notificationPrefs.setMode(clientModeToDeliveryMode(getClientSettings().notificationMode));
                    }
                    setPermissionMessage(
                      next === "granted"
                        ? "settings.notifications.permissionGranted"
                        : "settings.notifications.permissionDenied",
                    );
                  },
                  () => setPermissionMessage("settings.notifications.permissionUnavailable"),
                );
              }}
            >
              {t("settings.notifications.allowAction")}
            </Button>
          ) : null}
          <Select
            value={botAlerts}
            items={botAlertChoices}
            disabled={botAlertsSaving}
            onValueChange={(value) => {
              if (value === "needs_you" || value === "needs_you_and_results" || value === "off") {
                onBotAlertsChange(value);
              }
            }}
          >
            <SelectTrigger size="sm" aria-label={t("settings.notifications.botAlertsAria")}>
              <SelectValue />
            </SelectTrigger>
            <SelectPopup>
              {botAlertChoices.map(({ value, label }) => (
                <SelectItem key={value} value={value}>
                  {label}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        </div>
      }
    />
  );
}

function AllowNotificationsRow() {
  const t = useWebT();
  const mode = useClientSettings((settings) => settings.notificationMode);
  const [message, setMessage] = useState<string | null>(null);
  const permission = useNotificationPermission();
  if (!hasDesktopNotifications(mode) || permission === "granted" || permission === "unsupported") return null;
  return (
    <SettingsRow
      id="allow-notifications"
      title={t("settings.notifications.allowTitle")}
      description={t("settings.notifications.allowDescription")}
      status={message}
      control={
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            void Notification.requestPermission().then(
              (next) => {
                if (next === "granted") {
                  notificationPrefs.setMode(clientModeToDeliveryMode(getClientSettings().notificationMode));
                }
                setMessage(
                  next === "granted"
                    ? t("settings.notifications.permissionGranted")
                    : t("settings.notifications.permissionDenied"),
                );
              },
              () => setMessage(t("settings.notifications.permissionUnavailable")),
            );
          }}
        >
          {t("settings.notifications.allowAction")}
        </Button>
      }
    />
  );
}

/**
 * One notification now, through the same system path thread banners take, so the person can check that the OS lets
 * GOAT through (Windows Focus Assist, macOS Focus, a Linux session without a notification server). The OS never says
 * whether a banner showed, so the status says where to look when nothing appeared.
 */
function TestNotificationRow() {
  const t = useWebT();
  const permission = useNotificationPermission();
  const [message, setMessage] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  if (permission === "unsupported" || typeof window === "undefined" || !window.isSecureContext) return null;
  const show = (): string => {
    const notification = new Notification(t("settings.notifications.test.title"), {
      body: t("settings.notifications.test.body"),
      tag: "goat-test-notification",
    });
    notification.addEventListener("click", () => {
      notification.close();
      window.focus();
      void window.goat2Desktop?.revealWindow().catch(() => undefined);
    });
    return t("settings.notifications.test.sent");
  };
  const send = async () => {
    setMessage(null);
    setSending(true);
    const answer = await (Notification.permission === "default"
      ? Notification.requestPermission()
      : Promise.resolve(Notification.permission)
    ).catch(() => null);
    let next: string;
    if (answer === null) next = t("settings.notifications.permissionUnavailable");
    else if (answer !== "granted") next = t("settings.notifications.permissionDenied");
    else {
      // Some browsers expose Notification but refuse to construct one outside a service worker.
      try {
        next = show();
        notificationPrefs.setMode(clientModeToDeliveryMode(getClientSettings().notificationMode));
      } catch {
        next = t("settings.notifications.permissionUnavailable");
      }
    }
    setSending(false);
    setMessage(next);
  };
  return (
    <SettingsRow
      id="test-notification"
      title={t("settings.notifications.test.rowTitle")}
      description={t("settings.notifications.test.description")}
      status={message}
      control={
        <Button variant="outline" size="sm" disabled={sending} onClick={() => void send()}>
          {t("settings.notifications.test.action")}
        </Button>
      }
    />
  );
}

const TURN_COMPLETE_MODES: ReadonlyArray<TurnCompleteNotificationMode> = [
  "off",
  "unfocused",
  "long_only",
  "always",
];

const TURN_COMPLETE_LABEL_KEYS: Readonly<Record<TurnCompleteNotificationMode, WebTranslationKey>> = {
  off: "settings.notifications.turnComplete.off",
  unfocused: "settings.notifications.turnComplete.unfocused",
  long_only: "settings.notifications.turnComplete.longOnly",
  always: "settings.notifications.turnComplete.always",
};

/** Whether phone alerts wait while the person uses this computer. A host before phoneDelivery follows the older member. */
const phoneWaitsUntilAway = (s: HostNotificationSettings): boolean =>
  s.phoneDelivery === undefined ? s.phoneOnlyWhenAway !== false : s.phoneDelivery === "when_away";

/** Both members, so hosts and apps of either age read the same choice. */
const withPhoneWaiting = (s: HostNotificationSettings, wait: boolean): HostNotificationSettings =>
  ({ ...s, phoneDelivery: wait ? "when_away" : "always", phoneOnlyWhenAway: wait });

const HELD_ESCALATION_PRESETS = [0, 15, 30, 60] as const;

function isTurnCompleteMode(value: string | null): value is TurnCompleteNotificationMode {
  return value === "off" || value === "unfocused" || value === "long_only" || value === "always";
}

function browserTimeZone(): string | undefined {
  try {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return typeof tz === "string" && tz.length > 0 ? tz : undefined;
  } catch {
    return undefined;
  }
}

function isHhMm(value: string): boolean {
  return /^([01]\d|2[0-3]):[0-5]\d$/.test(value);
}

const DEFAULT_QUIET_HOURS: QuietHoursSettings = {
  enabled: false,
  start: "22:00",
  end: "08:00",
};

function HostDeliverySection({
  value,
  onChange,
  saving,
  status,
}: {
  readonly value: HostNotificationSettings;
  readonly onChange: (next: HostNotificationSettings) => void;
  readonly saving: boolean;
  readonly status: string | null;
}) {
  const t = useWebT();
  const quietHours = value.quietHours ?? DEFAULT_QUIET_HOURS;
  const phoneWaits = phoneWaitsUntilAway(value);
  const agentChoices = [
    { value: "all", label: t("settings.notifications.agentsAll") },
    { value: "owned_only", label: t("settings.notifications.agentsOwned") },
  ] satisfies ReadonlyArray<{ readonly value: AgentAlertScope; readonly label: string }>;
  const turnCompleteChoices = TURN_COMPLETE_MODES.map((mode) => ({
    value: mode,
    label: t(TURN_COMPLETE_LABEL_KEYS[mode]),
  }));
  const currentDelay = Number(value.heldEscalationSecs);
  const delayValues = HELD_ESCALATION_PRESETS.includes(
    currentDelay as (typeof HELD_ESCALATION_PRESETS)[number],
  )
    ? [...HELD_ESCALATION_PRESETS]
    : [...HELD_ESCALATION_PRESETS, currentDelay].sort((a, b) => a - b);
  const delayChoices = delayValues.map((seconds) => ({
    value: String(seconds),
    label:
      seconds === 0
        ? t("settings.notifications.immediate")
        : t("settings.notifications.seconds", { seconds }),
  }));

  return (
    <SettingsSection id="host-delivery-quiet-hours" title={t("settings.notifications.hostSectionTitle")}>
      <SettingsRow
        id="agent-notification-scope"
        title={t("settings.notifications.agentsTitle")}
        description={t("settings.notifications.agentsDescription")}
        control={
          <Select value={agentAlertScopeOf(value)} items={agentChoices} disabled={saving}
            onValueChange={(next) => {
              if (isAgentAlertScope(next)) onChange(withAgentAlertScope(value, next));
            }}>
            <SelectTrigger size="sm" className="w-full sm:w-56" aria-label={t("settings.notifications.agentsTitle")}><SelectValue /></SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {agentChoices.map(({ value: choiceValue, label }) => <SelectItem key={choiceValue} hideIndicator value={choiceValue}>{label}</SelectItem>)}
            </SelectPopup>
          </Select>
        }
      />
      <SettingsRow
        id="turn-complete-notifications"
        title={t("settings.notifications.turnCompleteTitle")}
        description={t("settings.notifications.turnCompleteDescription")}
        status={status}
        control={
          <Select
            value={value.turnCompleteMode}
            items={turnCompleteChoices}
            disabled={saving}
            onValueChange={(next) => {
              if (isTurnCompleteMode(next)) {
                onChange({ ...value, turnCompleteMode: next });
              }
            }}
          >
            <SelectTrigger
              size="sm"
              className="w-full sm:w-56"
              aria-label={t("settings.notifications.turnCompleteAria")}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectPopup align="end" alignItemWithTrigger={false}>
              {turnCompleteChoices.map(({ value: choiceValue, label }) => (
                <SelectItem key={choiceValue} hideIndicator value={choiceValue}>
                  {label}
                </SelectItem>
              ))}
            </SelectPopup>
          </Select>
        }
      />
      <SettingsRow
        id="quiet-hours"
        title={t("settings.notifications.quietHoursTitle")}
        description={t("settings.notifications.quietHoursDescription")}
        control={
          <div className="flex flex-wrap items-center justify-end gap-2">
            {quietHours.enabled ? (
              <>
                <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <span>{t("settings.notifications.quietHoursStartLabel")}</span>
                  <Input
                    type="time"
                    size="sm"
                    font="mono"
                    className="w-36"
                    aria-label={t("settings.notifications.quietHoursStartLabel")}
                    disabled={saving}
                    value={quietHours.start}
                    onChange={(event) => {
                      const nextStart = event.target.value;
                      if (!isHhMm(nextStart)) return;
                      onChange({
                        ...value,
                        quietHours: { ...quietHours, start: nextStart },
                      });
                    }}
                  />
                </label>
                <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <span>{t("settings.notifications.quietHoursEndLabel")}</span>
                  <Input
                    type="time"
                    size="sm"
                    font="mono"
                    className="w-36"
                    aria-label={t("settings.notifications.quietHoursEndLabel")}
                    disabled={saving}
                    value={quietHours.end}
                    onChange={(event) => {
                      const nextEnd = event.target.value;
                      if (!isHhMm(nextEnd)) return;
                      onChange({
                        ...value,
                        quietHours: { ...quietHours, end: nextEnd },
                      });
                    }}
                  />
                </label>
              </>
            ) : null}
            <Switch
              checked={quietHours.enabled}
              disabled={saving}
              aria-label={t("settings.notifications.quietHoursTitle")}
              onCheckedChange={(enabled) => {
                const timezone = quietHours.timezone ?? (enabled ? browserTimeZone() : undefined);
                onChange({
                  ...value,
                  quietHours: {
                    ...quietHours,
                    enabled,
                    ...(timezone !== undefined ? { timezone } : {}),
                  },
                });
              }}
            />
          </div>
        }
      />
      {quietHours.enabled ? (
        <SettingsRow
          id="quiet-hours-exempt-needs-you"
          title={t("settings.notifications.quietHoursExemptTitle")}
          description={t("settings.notifications.quietHoursExemptDescription")}
          control={
            <Switch
              checked={value.muteExemptNeedsYou}
              disabled={saving}
              aria-label={t("settings.notifications.quietHoursExemptTitle")}
              onCheckedChange={(muteExemptNeedsYou) => {
                onChange({ ...value, muteExemptNeedsYou });
              }}
            />
          }
        />
      ) : null}
      <SettingsRow
        id="phone-only-when-away"
        title={t("settings.notifications.phoneAwayTitle")}
        description={t(phoneWaits ? "settings.notifications.phoneAwayOnDescription" : "settings.notifications.phoneAwayDescription")}
        control={
          <Switch
            checked={phoneWaits}
            disabled={saving}
            aria-label={t("settings.notifications.phoneAwayTitle")}
            onCheckedChange={(wait) => onChange(withPhoneWaiting(value, wait))}
          />
        }
      />
      {phoneWaits ? (
        <SettingsRow
          id="held-escalation-delay"
          title={t("settings.notifications.heldEscalationTitle")}
          description={t("settings.notifications.heldEscalationDescription")}
          control={
            <Select
              value={String(currentDelay)}
              items={delayChoices}
              disabled={saving}
              onValueChange={(next) => {
                const parsed = Number(next);
                if (Number.isFinite(parsed) && parsed >= 0) {
                  onChange({ ...value, heldEscalationSecs: parsed });
                }
              }}
            >
              <SelectTrigger
                size="sm"
                className="w-full sm:w-44"
                aria-label={t("settings.notifications.heldEscalationAria")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectPopup align="end" alignItemWithTrigger={false}>
                {delayChoices.map(({ value: choiceValue, label }) => (
                  <SelectItem key={choiceValue} hideIndicator value={choiceValue}>
                    {label}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          }
        />
      ) : null}
      <SettingsRow
        id="hide-notification-previews"
        title={t("settings.notifications.hidePreviewsTitle")}
        description={t("settings.notifications.hidePreviewsDescription")}
        control={
          <Switch
            checked={value.hidePreviews === true}
            disabled={saving}
            aria-label={t("settings.notifications.hidePreviewsTitle")}
            onCheckedChange={(hidePreviews) => {
              onChange({ ...value, hidePreviews });
            }}
          />
        }
      />
    </SettingsSection>
  );
}
