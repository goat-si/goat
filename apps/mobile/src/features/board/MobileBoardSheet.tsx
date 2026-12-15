import type { ReactNode } from "react";
import {
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  Text,
  useWindowDimensions,
  View,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";

export function MobileBoardSheet({
  visible,
  onClose,
  onBack,
  children,
}: {
  readonly visible: boolean;
  readonly onClose: () => void;
  readonly onBack?: () => void;
  readonly children: ReactNode;
}) {
  const { height, width } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const gt = useSafeGT();
  return (
    <Modal transparent visible={visible} animationType="none" onRequestClose={onBack ?? onClose}>
      <KeyboardAvoidingView
        className="flex-1 justify-end"
        behavior={Platform.OS === "ios" ? "padding" : "height"}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Close board")}
          onPress={onClose}
          className="absolute inset-0 bg-backdrop"
        />
        <View
          className="bg-screen border border-border rounded-t-2xl"
          style={{
            height: Math.round(
              (height - insets.top - insets.bottom) * (width >= 700 ? 0.85 : 0.62),
            ),
            paddingBottom: insets.bottom,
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
    </Modal>
  );
}
