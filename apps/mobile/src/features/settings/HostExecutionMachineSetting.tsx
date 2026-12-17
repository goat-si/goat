import { useState } from "react";
import { View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { MachineAction, MachinePicker } from "../../components/ui/MachinePicker";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import { SettingsSection } from "./components/SettingsSection";

export function HostExecutionMachineSetting() {
  const gt = useSafeGT();
  const host = useExecutionMachine();
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  if (!host.primary || !host.settings) return null;
  const value = host.settings.defaultExecutionMachine;
  const disabled = saving || !host.settings.canWrite;
  const save = async (next: string | null) => {
    if (disabled || next === null) return;
    setSaving(true);
    setFailed(!(await host.save(next)));
    setSaving(false);
  };
  return (
    <SettingsSection title={host.localName}>
      <View className="px-4">
        {value === undefined ? (
          <Text className="py-3 text-sm text-foreground-muted">
            {gt("Update {machine} to choose a default machine.", { machine: host.localName })}
          </Text>
        ) : (
          <>
            <MachinePicker
              catalog={host}
              mode="settings"
              value={value}
              disabled={disabled}
              onChange={(next) => void save(next)}
            />
            {value !== "last" ? (
              <MachineAction
                title={gt("Reset to Last used")}
                disabled={disabled}
                onPress={() => void save("last")}
              />
            ) : null}
            {failed ? (
              <Text accessibilityRole="alert" className="pb-3 text-sm text-danger-foreground">
                {gt("The computer did not save the setting.")}
              </Text>
            ) : null}
          </>
        )}
      </View>
    </SettingsSection>
  );
}
