// GOAT 2 seam (lane P5-N): Settings › Notifications. v1 renders the Thread notifications row inside its "Notifications"
// section of Settings › General (components/settings/SettingsPanels.tsx:818-835 @ 916b5ccc1b2) and the Bot alerts section
// on the GOAT Bot page (GoatBotSettingsPage.tsx:204, GoatBotAlertSettings.tsx); GOAT 2 has a Notifications page
// (apps/web/src/settings/SettingsNav.tsx) and shows both here, inside the toast providers v1's root mounts.
// - Thread notifications: v1's NotificationSettings row, verbatim (mode, permission request, its messages).
// - Thread alerts: GOAT 2 row (PRD part6/health.md 알림: results only when turned on, structure/71 O-5), with v1's
//   choice labels for the same values (goatBotAlertChoices, packages/client-runtime/src/goatBot/attention.ts:26-30).
//   In-app toasts (v1's "In-app notifications" row, default off) are not carried.
// - Bot alerts: v1's GoatBotAlertRow (GoatBotAlertSettings.tsx:32-103) for GOAT 2's one computer: same labels, the
//   "Allow notifications" button while permission is missing, the same description and messages.
import { useState } from "react";
import { NotificationSettings } from "../../components/settings/NotificationSettings";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../../components/ui/select";
import { AnchoredToastProvider, ToastProvider } from "../../components/ui/toast";
import type * as Api from "./surfaces.types.ts";

type Props = import("react").ComponentProps<typeof Api.NotificationSettingsScreen>;
type ThreadAlerts = Props["threadAlerts"];
type BotAlerts = Props["botAlerts"];

const THREAD_ALERT_CHOICES: ReadonlyArray<{ value: ThreadAlerts; label: string }> = [
  { value: "needs_you", label: "Needs you" },
  { value: "needs_you_and_results", label: "Needs you and results" },
];
const BOT_ALERT_CHOICES: ReadonlyArray<{ value: BotAlerts; label: string }> = [
  { value: "needs_you", label: "Needs you" },
  { value: "needs_you_and_results", label: "Needs you and results" },
  { value: "off", label: "Off" },
];

export function NotificationSettingsScreen(props: Props) {
  return (
    <ToastProvider>
      <AnchoredToastProvider>
        <SettingsPageContainer>
          <SettingsSection id="behavior" title="Notifications">
            <NotificationSettings />
            <SettingsRow
              id="thread-alerts"
              title="Thread alerts"
              description="Needs you: approvals, questions, decisions and sign-in codes. Results add threads that finish or fail. The thread you are looking at never notifies."
              control={
                <Select
                  value={props.threadAlerts}
                  items={THREAD_ALERT_CHOICES}
                  onValueChange={(value) => {
                    if (value === "needs_you" || value === "needs_you_and_results") props.onThreadAlertsChange(value);
                  }}
                >
                  <SelectTrigger size="sm" className="w-full sm:w-56" aria-label="Thread alerts">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectPopup align="end" alignItemWithTrigger={false}>
                    {THREAD_ALERT_CHOICES.map(({ value, label }) => (
                      <SelectItem key={value} hideIndicator value={value}>
                        {label}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              }
            />
          </SettingsSection>
          <SettingsSection id="goat-bot-alerts" title="Bot alerts">
            <BotAlertRow {...props} />
          </SettingsSection>
        </SettingsPageContainer>
      </AnchoredToastProvider>
    </ToastProvider>
  );
}

function BotAlertRow({ botAlerts, onBotAlertsChange, botAlertsStatus, botAlertsSaving }: Props) {
  const [permissionMessage, setPermissionMessage] = useState<string | null>(null);
  return (
    <SettingsRow
      title="This computer"
      description="Show notifications from this computer while GOAT is running."
      status={botAlertsStatus ?? permissionMessage}
      control={
        <div className="flex flex-wrap items-center justify-end gap-2">
          {botAlerts !== "off" && typeof Notification !== "undefined" && Notification.permission !== "granted" ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                void Notification.requestPermission().then(
                  (permission) => {
                    setPermissionMessage(
                      permission === "granted"
                        ? "Notifications allowed."
                        : "Allow notifications in your browser or system settings.",
                    );
                  },
                  () => setPermissionMessage("Notifications are unavailable in this browser."),
                );
              }}
            >
              Allow notifications
            </Button>
          ) : null}
          <Select
            value={botAlerts}
            items={BOT_ALERT_CHOICES}
            disabled={botAlertsSaving}
            onValueChange={(value) => {
              if (value === "needs_you" || value === "needs_you_and_results" || value === "off") onBotAlertsChange(value);
            }}
          >
            <SelectTrigger size="sm" aria-label="Bot alerts on this computer">
              <SelectValue />
            </SelectTrigger>
            <SelectPopup>
              {BOT_ALERT_CHOICES.map(({ value, label }) => (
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

