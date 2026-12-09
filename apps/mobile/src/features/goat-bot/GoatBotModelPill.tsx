import { View } from "react-native";

import { ComposerInlineControl } from "../../components/ComposerToolbar";
import { ProviderIcon } from "../../components/ProviderIcon";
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
  readonly onOpenSettings?: () => void;
}) {
  const { menu } = props;
  const provider = menu.provider ?? null;
  const iconOnly = props.iconOnly === true;
  return <View style={SHRINK}>
    <ComposerInlineControl
      accessibilityLabel={menu.accessibilityLabel}
      accessibilityHint="Chooses the model"
      label={menu.label}
      labelEllipsizeMode="tail"
      emphasized
      disabled={!menu.opens || !menu.canChange || !props.onOpenSettings}
      iconOnly={iconOnly}
      icon={provider === null && iconOnly ? "cpu" : undefined}
      renderIcon={
        provider === null ? undefined : (size) => <ProviderIcon provider={provider} size={size} />
      }
      maxWidth="100%"
      onPress={props.onOpenSettings}
    />
  </View>;
}
