import type { MenuAction } from "@react-native-menu/menu";
import { Platform } from "react-native";

import { ComposerInlineControl } from "../../components/ComposerToolbar";
import { ProviderIcon } from "../../components/ProviderIcon";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { Menu } from "../../components/ui/Menu";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";

// The control shares the toolbar row with + and the mic and Send; its menu wrapper gives way so a
// long name truncates rather than push them out.
const SHRINK = { flexShrink: 1, minWidth: 0 } as const;

/**
 * The composer's model control, drawn as a coding thread's (ComposerInlineControl): the model's
 * provider icon, its name and a chevron, which open the bot's model menu.
 */
export function GoatBotModelPill(props: {
  readonly menu: GoatBotModelPillMenu;
  readonly iconOnly?: boolean;
}) {
  const { menu } = props;
  const provider = menu.provider ?? null;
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
      iconOnly={props.iconOnly === true && provider !== null}
      renderIcon={
        provider === null ? undefined : (size) => <ProviderIcon provider={provider} size={size} />
      }
      maxWidth="100%"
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
