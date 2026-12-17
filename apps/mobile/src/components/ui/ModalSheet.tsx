import type { ReactNode } from "react";
import { KeyboardAvoidingView, Platform, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useSafeGT } from "../../i18n/safeGT";
import { AdaptiveSheetContainer } from "./AdaptiveSheetContainer";
import { SymbolView } from "./AppSymbol";
import { AppText as Text } from "./AppText";

/**
 * A sheet presented with React Native's Modal (iOS form sheet, Android full screen), the same presentation as the
 * machine switcher. Its content stays interactive and re-renders while it is up, and a second one can open right after
 * the first closes, which the native-stack Sheet (components/ui/Sheet) does not do from the workspace root. It rotates
 * with the app and keeps its content in a centered column on tablets and unfolded foldables.
 */
export function ModalSheet(props: {
  readonly title: string;
  readonly onClose: () => void;
  readonly children: ReactNode;
  readonly testID?: string;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const ios = Platform.OS === "ios";
  return (
    <AdaptiveSheetContainer
      visible
      presentationStyle={ios ? "formSheet" : "fullScreen"}
      allowSwipeDismissal={ios}
      animationType="slide"
      onRequestClose={props.onClose}
      className="flex-1 bg-sheet-solid"
    >
      <KeyboardAvoidingView
        testID={props.testID}
        behavior={ios ? "padding" : undefined}
        className="flex-1"
        style={{ paddingTop: ios ? 0 : insets.top }}
      >
        <View style={{ minHeight: 56, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 16 }}>
          <Text accessibilityRole="header" numberOfLines={1} className="flex-1 font-goat-semibold text-foreground" style={{ fontSize: 18 }}>
            {props.title}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Close")}
            hitSlop={8}
            onPress={props.onClose}
            className="size-9 items-center justify-center rounded-full border border-border bg-card active:opacity-70"
          >
            <SymbolView name="xmark" size={14} tintColorClassName="accent-foreground" type="monochrome" />
          </Pressable>
        </View>
        {props.children}
      </KeyboardAvoidingView>
    </AdaptiveSheetContainer>
  );
}

