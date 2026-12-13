import { Toolbar } from "../../components/ui/Toolbar";
import { useSafeGT } from "../../i18n/safeGT";
import { useNavigation, type ParamListBase } from "@react-navigation/native";
import type { NativeStackNavigationProp } from "@react-navigation/native-stack";
import type { HomeHeaderProps } from "./HomeHeader.types";

export type { HomeHeaderEnvironment } from "./HomeHeader.types";

/**
 * The iOS thread list lives in the workspace, whose WorkspaceToolbar owns its header and search.
 * GOAT adds its own left toolbar buttons: Notes, and the GOAT Bot toggle.
 */
export function HomeHeader(props: HomeHeaderProps) {
  const gt = useSafeGT();
  const navigation = useNavigation<NativeStackNavigationProp<ParamListBase>>();
  if (props.usesWorkspaceToolbar) return null;
  return (
    <Toolbar placement="left">
      <Toolbar.Button
        accessibilityLabel={gt("Open notes")}
        icon="doc.text"
        onPress={() => navigation.navigate("Notes")}
      />
    </Toolbar>
  );
}
