import type { ReactNode } from "react";
import { KeyboardAvoidingView, Platform, Pressable, Text, useWindowDimensions, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { deriveAdaptiveViewport, deriveBoardSheetFrame } from "../../lib/adaptive-viewport";
import { useAdaptiveViewport } from "../../native/adaptive-layout-context";

/**
 * The Board bottom sheet. A phone keeps the full-width sheet; a tablet or an unfolded foldable gets a
 * centered card (at most 880) that stays on one side of a separating fold and uses almost all of a
 * short landscape window. The keyboard shrinks the card (it never pushes it off the top).
 *
 * The fold's insets sit outside the KeyboardAvoidingView, so it measures the keyboard against the band
 * the card lives in: a keyboard in a tabletop's lower half leaves the card alone, and only the part of
 * a taller keyboard that reaches into the band shrinks it. It pads on both platforms: padding reads
 * the band's current frame on every keyboard and layout change, where Android's "height" behavior
 * keeps the first frame it measured (a fold posture change with the Board open would leave it stale).
 */
export function MobileBoardSheet({
  visible,
  onClose,
  onBack,
  onDismiss,
  children,
}: {
  readonly visible: boolean;
  readonly onClose: () => void;
  readonly onBack?: () => void;
  readonly onDismiss?: () => void;
  readonly children: ReactNode;
}) {
  const { height, width } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const gt = useSafeGT();
  const viewport =
    useAdaptiveViewport() ?? deriveAdaptiveViewport({ width, height, platform: Platform.OS, safeArea: insets });
  const frame = deriveBoardSheetFrame(viewport, { top: insets.top, bottom: insets.bottom, height });
  return (
    <AdaptiveSheetContainer
      layout="window"
      transparent
      visible={visible}
      animationType="none"
      onDismiss={onDismiss}
      onRequestClose={onBack ?? onClose}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Close board")}
        onPress={onClose}
        className="absolute inset-0 bg-backdrop"
      />
      <View
        testID="mobile-board-band"
        className="flex-1"
        pointerEvents="box-none"
        style={{ paddingTop: frame.topInset, paddingBottom: frame.bottomInset }}
      >
        <KeyboardAvoidingView
          testID="mobile-board-keyboard"
          className="flex-1 justify-end"
          pointerEvents="box-none"
          behavior="padding"
        >
          <View
            testID="mobile-board-sheet"
            className="bg-screen border border-border rounded-t-2xl"
            style={{
              width: frame.width,
              marginLeft: frame.left,
              alignSelf: "flex-start",
              height: frame.height,
              flexShrink: 1,
              paddingBottom: frame.bottomInset > 0 ? 0 : insets.bottom,
            }}
          >
            <View className="items-center py-2">
              <View className="h-1 w-9 rounded-full bg-border" />
            </View>
            <View className="flex-row items-center px-4">
              <Text className="flex-1 font-medium text-foreground">{gt("Board")}</Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Close board")}
                onPress={onClose}
                className="min-h-11 min-w-11 items-center justify-center"
              >
                <SymbolView name="xmark" size={18} tintColorClassName="accent-icon-muted" />
              </Pressable>
            </View>
            {children}
          </View>
        </KeyboardAvoidingView>
      </View>
    </AdaptiveSheetContainer>
  );
}
