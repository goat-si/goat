import { NativeHeaderToolbar } from "../../native/NativeHeaderToolbar";
import { NativeThemeHost } from "./NativeThemeHost.android";
import { HorizontalFloatingToolbar, RNHostView } from "@expo/ui/jetpack-compose";
import type { ToolbarProps } from "./Toolbar.types";

import { flattenThemeColor } from "../../lib/mobileTheme";
import { useControlTheme } from "./useControlTheme";

function ToolbarRoot(props: ToolbarProps) {
  const { colors } = useControlTheme();
  if (props.placement) return <NativeHeaderToolbar {...props} />;
  const surface = colors["--color-screen"];
  const toolbarContainerColor = flattenThemeColor(colors["--color-grouped-card"], surface);
  const toolbarContentColor = flattenThemeColor(colors["--color-foreground"], surface);
  return (
    <NativeThemeHost
      matchContents
      ignoreSafeAreaKeyboardInsets
      style={{ alignSelf: "center", maxWidth: "100%" }}
    >
      <HorizontalFloatingToolbar
        colors={{
          toolbarContainerColor,
          toolbarContentColor,
        }}
      >
        <RNHostView matchContents>{props.children}</RNHostView>
      </HorizontalFloatingToolbar>
    </NativeThemeHost>
  );
}

export const Toolbar = Object.assign(ToolbarRoot, {
  Button: NativeHeaderToolbar.Button,
  Custom: NativeHeaderToolbar.Custom,
  Label: NativeHeaderToolbar.Label,
  Menu: NativeHeaderToolbar.Menu,
  MenuAction: NativeHeaderToolbar.MenuAction,
  SearchBarSlot: NativeHeaderToolbar.SearchBarSlot,
  Spacer: NativeHeaderToolbar.Spacer,
});
