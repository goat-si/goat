import { MemoryOperationId } from "@goat2/contracts";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { Platform, Pressable, TextInput, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import * as Crypto from "expo-crypto";
import { AppText as Text } from "../../components/ui/AppText";
import { fallbackTranslate, useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { formatSettingsError } from "./components/settingsErrorCopy";

export const operationId = () => MemoryOperationId.make(Crypto.randomUUID());
export function failureMessage(
  result: Parameters<typeof squashAtomCommandFailure>[0],
  gt: SafeGTFn = fallbackTranslate,
) {
  return failureMessageWithFallback(result, gt("The request could not be completed."));
}
export function failureMessageWithFallback(
  result: Parameters<typeof squashAtomCommandFailure>[0],
  fallback: string,
) {
  const failure = squashAtomCommandFailure(result);
  return formatSettingsError(failure, fallback);
}
export function Copy({ children }: { readonly children: React.ReactNode }) {
  return (
    <Text selectable className="p-3 text-sm text-foreground-muted">
      {children}
    </Text>
  );
}
export function Action(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly tone?: "danger";
}) {
  return <SettingsActionRow icon="brain" {...props} />;
}
export function Field(props: {
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly disabled?: boolean;
  readonly multiline?: boolean;
}) {
  return (
    <View className="gap-2 p-3">
      <Text className="text-sm text-foreground-muted">{props.label}</Text>
      <TextInput
        accessibilityLabel={props.label}
        value={props.value}
        onChangeText={props.onChange}
        editable={!props.disabled}
        multiline={props.multiline}
        className="rounded-lg border border-border p-3 text-foreground"
      />
    </View>
  );
}

export function MemoryConfirmation({
  title,
  message,
  label,
  onConfirm,
  onClose,
}: {
  title: string;
  message: string;
  label: string;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const gt = useSafeGT();
  return (
    <AdaptiveSheetContainer
      layout="window"
      visible
      transparent
      navigationBarTranslucent={Platform.OS !== "ios"}
      animationType="none"
      onRequestClose={onClose}
    >
      <View className="flex-1 bg-backdrop" accessibilityViewIsModal>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Cancel")}
          onPress={onClose}
          className="absolute inset-0"
        />
        <AdaptiveOverlayFrame className="justify-center p-6">
        <View className="w-full max-w-[560px] gap-1 self-center overflow-hidden rounded-[24px] border border-border bg-card p-4">
          <Copy>{title}</Copy>
          <Copy>{message}</Copy>
          <Action label={gt("Cancel")} onPress={onClose} />
          <Action label={label} tone="danger" onPress={onConfirm} />
        </View>
        </AdaptiveOverlayFrame>
      </View>
    </AdaptiveSheetContainer>
  );
}
