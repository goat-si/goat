import type { MenuAction } from "@react-native-menu/menu";
import { Platform } from "react-native";

import { ComposerInlineControl } from "../../components/ComposerToolbar";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { Menu } from "../../components/ui/Menu";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";

// The control sits between the box and Send; its menu wrapper must give way so a long name truncates.
const SHRINK = { flexShrink: 1, minWidth: 0 } as const;
/** In the one-row composer the model leaves most of the row to the box, as a coding thread's does. */
const ONE_ROW_MAX_WIDTH = 132;

/**
 * The composer's model control, drawn as a coding thread's (ComposerInlineControl): the model's
 * name and a chevron, which open the bot's model menu.
 */
export function GoatBotModelPill(props: {
  readonly menu: GoatBotModelPillMenu;
  /** The box has risen above the row, so the name may take the row's free width. */
  readonly wide?: boolean;
}) {
  const { menu } = props;
  const actions: MenuAction[] = menu.items.map((item) => ({
    id: item.id,
    title: item.title,
    ...(item.subtitle ? { subtitle: item.subtitle } : {}),
    state: item.selected ? "on" : "off",
    attributes: { disabled: !menu.canChange },
  }));
  const control = (onPress?: () => void) => (
    <ComposerInlineControl
      accessibilityLabel={menu.accessibilityLabel}
      accessibilityHint="Chooses the model"
      label={menu.label}
      emphasized
      disabled={!menu.opens}
      maxWidth={props.wide ? "100%" : ONE_ROW_MAX_WIDTH}
      onPress={onPress}
    />
  );
  if (!menu.opens) return control();
  if (Platform.OS === "android") {
    return (
      <AndroidAnchoredMenu
        style={SHRINK}
        title={menu.title}
        actions={actions}
        onPressAction={({ nativeEvent }) => menu.select(nativeEvent.event)}
      >
        {(open) => control(open)}
      </AndroidAnchoredMenu>
    );
  }
  return (
    <Menu
      style={SHRINK}
      title={menu.title}
      actions={actions}
      shouldOpenOnLongPress={false}
      onPressAction={({ nativeEvent }) => menu.select(nativeEvent.event)}
    >
      {control()}
    </Menu>
  );
}
