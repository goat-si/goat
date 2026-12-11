import { useSafeGT } from "../../../i18n/safeGT";
import { SettingsSection } from "./SettingsSection";
import { SettingsSwitchRow } from "./SettingsSwitchRow";

export function FinalConfirmSettingsSection(props: {
  readonly value: boolean | null;
  readonly disabled: boolean;
  readonly onValueChange: (value: boolean) => void;
}) {
  const gt = useSafeGT();
  return (
    <SettingsSection title={gt("Final confirmation")}>
      <SettingsSwitchRow
        icon="checkmark.shield"
        label={gt("Final confirmation before external actions")}
        subtitle={gt(
          "Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.",
        )}
        value={props.value}
        disabled={props.disabled}
        onValueChange={props.onValueChange}
      />
    </SettingsSection>
  );
}
