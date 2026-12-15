import type { ReactNode } from "react";
import { Platform, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { MOBILE_CHROME_MAX_FONT_SCALE } from "../../lib/typography";
import {
  isMobilePreviewDemoAllowed,
  useMobilePreviewDemoState,
} from "../showcase/mobilePreviewDemo";
import { AccountAvatarButton } from "./AccountMenuPopover";

/**
 * One top bar for the Bots, Threads, Inbox and Library tabs. The avatar, the row and the trailing
 * button sit at the same place on every tab; only the title differs. GOAT 1 had one shared
 * native header for all tabs (v1 apps/mobile/src/features/workspace/WorkspaceRootScreen.tsx:153-180
 * at aff016ec448), so a tab switch never moved its chrome.
 */
export const WORKSPACE_TAB_HEADER = {
  rowHeight: 52,
  edge: 16,
  // Keep slot + gap at 52 so a wider target never takes space from the title.
  gap: Platform.OS === "android" ? 4 : 8,
  slot: Platform.OS === "android" ? 48 : 44,
  button: 38,
  icon: 18,
} as const;

const ROW_STYLE = {
  flexDirection: "row",
  alignItems: "center",
  height: WORKSPACE_TAB_HEADER.rowHeight,
  paddingHorizontal: WORKSPACE_TAB_HEADER.edge,
  gap: WORKSPACE_TAB_HEADER.gap,
} as const;
const LEADING_STYLE = {
  width: WORKSPACE_TAB_HEADER.slot,
  height: WORKSPACE_TAB_HEADER.slot,
  alignItems: "flex-start",
  justifyContent: "center",
} as const;
const TITLE_STYLE = {
  flex: 1,
  minWidth: 0,
  flexDirection: "row",
  alignItems: "center",
  justifyContent: "center",
} as const;
const TRAILING_STYLE = {
  width: WORKSPACE_TAB_HEADER.slot,
  height: WORKSPACE_TAB_HEADER.slot,
  alignItems: "flex-end",
  justifyContent: "center",
} as const;
const BUTTON_STYLE = {
  width: WORKSPACE_TAB_HEADER.button,
  height: WORKSPACE_TAB_HEADER.button,
  borderRadius: WORKSPACE_TAB_HEADER.button / 2,
} as const;

export function WorkspaceTabHeader(props: {
  readonly onOpenAccountMenu: () => void;
  /** The only part that differs per tab. */
  readonly title: ReactNode;
  /** One button, normally a WorkspaceTabHeaderButton. */
  readonly trailing: ReactNode;
  /** Rows under the top row, such as an open search field. */
  readonly children?: ReactNode;
}) {
  const insets = useSafeAreaInsets();
  const demo = useMobilePreviewDemoState();
  const accountLabel = demo.enabled && isMobilePreviewDemoAllowed() ? demo.accountName : "G";
  return (
    <View testID="workspace-tab-header" style={{ paddingTop: insets.top }}>
      <View testID="workspace-tab-header-row" style={ROW_STYLE}>
        <View testID="workspace-tab-header-leading" style={LEADING_STYLE}>
          <AccountAvatarButton label={accountLabel} onPress={props.onOpenAccountMenu} />
        </View>
        <View testID="workspace-tab-header-title" style={TITLE_STYLE}>
          {props.title}
        </View>
        <View testID="workspace-tab-header-trailing" style={TRAILING_STYLE}>
          {props.trailing}
        </View>
      </View>
      {props.children}
    </View>
  );
}

/** A plain tab title, in the root header's title style (GOAT 2 Stack.tsx GLASS_HEADER_OPTIONS). */
export function WorkspaceTabHeaderTitle(props: { readonly children: string }) {
  return (
    <Text
      accessibilityRole="header"
      numberOfLines={1}
      maxFontSizeMultiplier={MOBILE_CHROME_MAX_FONT_SCALE}
      className="font-goat-semibold text-[18px] text-foreground"
    >
      {props.children}
    </Text>
  );
}

export function WorkspaceTabHeaderButton(props: {
  readonly accessibilityLabel: string;
  readonly icon: AppSymbolName;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.accessibilityLabel}
      onPress={props.onPress}
      className="size-full items-end justify-center active:opacity-75"
    >
      <GlassSurface style={BUTTON_STYLE} className="items-center justify-center">
        <SymbolView
          name={props.icon}
          size={WORKSPACE_TAB_HEADER.icon}
          tintColorClassName="accent-icon"
        />
      </GlassSurface>
    </Pressable>
  );
}
