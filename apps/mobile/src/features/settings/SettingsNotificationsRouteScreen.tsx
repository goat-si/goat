import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT } from "../../i18n/safeGT";
import { GoatBotLocalNotificationsSettings } from "./GoatBotLocalNotificationsSettings";
import { HostNotificationSettingsSection } from "./HostNotificationSettingsSection";
import { SettingsScreen } from "./components/SettingsScreen";

export function SettingsNotificationsRouteScreen() {
  const gt = useSafeGT();
  return (
    <SettingsScreen title={gt("Notifications")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-6 px-5 pt-4 pb-8"
      >
        <GoatBotLocalNotificationsSettings />
        <HostNotificationSettingsSection />
      </ScrollView>
    </SettingsScreen>
  );
}
