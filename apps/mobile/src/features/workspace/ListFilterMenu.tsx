import { Pressable } from "react-native";
import { Chip } from "../../components/ui/Chip";
import { Menu } from "../../components/ui/Menu";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import type { MenuProps } from "../../components/ui/Menu.types";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";

export function ListFilterMenu(props: {
  readonly label: string;
  readonly accessibilityLabel: string;
  readonly active?: boolean;
  readonly icon?: boolean;
  readonly actions: MenuProps["actions"];
  readonly onSelect: (id: string) => void;
}) {
  const { themeAppearance } = useAppearancePreferences();
  return (
    <Menu
      title={props.accessibilityLabel}
      actions={props.actions}
      accessibilityRole="button"
      accessibilityLabel={props.accessibilityLabel}
      accessibilityState={{ selected: Boolean(props.active) }}
      onPressAction={({ nativeEvent }) => props.onSelect(nativeEvent.event)}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.accessibilityLabel}
        accessibilityState={{ selected: Boolean(props.active) }}
        hitSlop={6}
      >
        <Chip
          label={props.label}
          selected={props.active}
          icon={props.icon ? "line.3.horizontal.decrease" : undefined}
          trailingIcon={props.icon ? undefined : "chevron.down"}
          glass
          colorScheme={themeAppearance}
          maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
        />
      </Pressable>
    </Menu>
  );
}
