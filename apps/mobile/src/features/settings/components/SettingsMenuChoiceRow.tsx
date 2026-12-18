import type { MenuAction } from "@react-native-menu/menu";
import { Pressable } from "react-native";

import { SymbolView, type AppSymbolName } from "../../../components/ui/AppSymbol";
import { ListRowLayout } from "../../../components/ui/ListRowLayout";
import { Menu } from "../../../components/ui/Menu";

/**
 * A settings row that shows its current choice and opens the native menu to change it. Sections whose
 * other rows are switches use it for a small fixed set of choices, so the section keeps one row grammar
 * (PHIL-05). The flat native menu marks the current choice with its own checkmark.
 */
export function SettingsMenuChoiceRow<Value extends string>(props: {
  readonly icon: AppSymbolName;
  readonly label: string;
  readonly options: readonly { readonly value: Value; readonly label: string }[];
  readonly selected: Value;
  readonly disabled?: boolean;
  readonly onSelect: (value: Value) => void;
}) {
  const selectedLabel = props.options.find((option) => option.value === props.selected)?.label ?? "";
  const actions: MenuAction[] = props.options.map((option) => ({
    id: option.value,
    title: option.label,
    state: option.value === props.selected ? "on" : "off",
    attributes: props.disabled ? { disabled: true } : undefined,
  }));
  const accessibilityLabel = props.label + ", " + selectedLabel;
  const accessibilityState = { disabled: Boolean(props.disabled) };
  return (
    // Android's anchored menu becomes the button itself, so it carries the row's label and disabled state too.
    <Menu
      actions={actions}
      accessibilityLabel={accessibilityLabel}
      accessibilityState={accessibilityState}
      onPressAction={({ nativeEvent }) => {
        const next = props.options.find((option) => option.value === nativeEvent.event);
        if (next && !props.disabled) props.onSelect(next.value);
      }}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={accessibilityState}
        className="bg-grouped-card active:bg-row-hover"
      >
        <ListRowLayout
          icon={props.icon}
          label={props.label}
          detail={selectedLabel}
          disabled={props.disabled}
          accessory={
            <SymbolView
              name="chevron.down"
              size={14}
              tintColorClassName="accent-chevron"
              type="monochrome"
            />
          }
        />
      </Pressable>
    </Menu>
  );
}
