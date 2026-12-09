import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput, type AppTextInputProps } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";

export function PairingInputRow({
  label,
  ...inputProps
}: Omit<AppTextInputProps, "accessibilityLabel" | "className"> & {
  readonly label: string;
}) {
  // Label stacks above input so translated strings and large Dynamic Type never clip or squeeze typing space.
  return (
    <View collapsable={false} className="gap-1 px-4 py-2.5">
      <Text
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        className="text-xs font-goat-medium text-foreground-muted"
      >
        {label}
      </Text>
      <AppTextInput
        {...inputProps}
        accessibilityLabel={label}
        autoCapitalize="none"
        autoCorrect={false}
        lineBreakModeIOS="middle"
        textAlignVertical="center"
        className="min-h-11 rounded-none border-0 bg-transparent p-0 text-base leading-[23px]"
      />
    </View>
  );
}

function ManualSubmitButton(props: {
  readonly label: string;
  readonly disabled: boolean;
  readonly onPress: () => void;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onPress={props.onPress}
      className={cn(
        "min-h-11 self-start rounded-full bg-foreground px-5 py-2.5 active:opacity-70",
        props.disabled ? "opacity-40" : undefined,
      )}
    >
      <Text className="text-sm font-goat-medium text-screen">{props.label}</Text>
    </Pressable>
  );
}

export interface PairingManualSectionProps {
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  readonly penLinkInput: string;
  readonly onChangePenLink: (value: string) => void;
  readonly onSubmitPenLink: () => void;
  readonly penSubmitDisabled: boolean;
  readonly hostInput: string;
  readonly codeInput: string;
  readonly onChangeHost: (value: string) => void;
  readonly onChangeCode: (value: string) => void;
  readonly onSubmitHub: () => void;
  readonly hubSubmitDisabled: boolean;
  readonly isSubmitting: boolean;
  readonly hasHubError: boolean;
  readonly onFocusPenInput?: () => void;
  readonly onFocusHubInput?: () => void;
}

export function PairingManualSection(props: PairingManualSectionProps) {
  const gt = useSafeGT();

  return (
    <View collapsable={false} className="gap-3">
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: props.expanded }}
        onPress={props.onToggleExpanded}
        className="min-h-13 flex-row items-center justify-between gap-3 rounded-[26px] border-continuous bg-grouped-card px-4 py-3 active:opacity-70"
      >
        <Text className="min-w-0 flex-1 text-base text-foreground">{gt("Advanced")}</Text>
        <SymbolView
          name={props.expanded ? "chevron.up" : "chevron.down"}
          size={14}
          tintColorClassName="accent-chevron"
          type="monochrome"
        />
      </Pressable>

      {props.expanded ? (
        <View collapsable={false} className="gap-3">
          <Text className="px-4 text-sm font-goat-medium text-foreground-muted">
            {gt("Or paste a Pen pairing link")}
          </Text>
          <View
            collapsable={false}
            className="overflow-hidden rounded-[26px] border-continuous bg-grouped-card"
          >
            <PairingInputRow
              label={gt("Pen link")}
              keyboardType="url"
              placeholder="goat2://pair?pen=…"
              returnKeyType="go"
              value={props.penLinkInput}
              onFocus={props.onFocusPenInput}
              onChangeText={props.onChangePenLink}
              onSubmitEditing={props.onSubmitPenLink}
            />
          </View>
          <View collapsable={false} className="px-1">
            <ManualSubmitButton
              label={gt("Pair with link")}
              disabled={props.penSubmitDisabled}
              onPress={props.onSubmitPenLink}
            />
          </View>
          <Text className="px-4 text-sm leading-normal text-foreground-muted">
            {gt(
              "Paste a goat2://pair?pen=… link from GOAT Desktop to verify a 6-digit code without using the camera.",
            )}
          </Text>

          <Text className="px-4 pt-3 text-sm font-goat-medium text-foreground-muted">
            {gt("Enter address manually")}
          </Text>
          <View
            collapsable={false}
            className={cn(
              "overflow-hidden rounded-[26px] border-continuous border bg-grouped-card",
              props.hasHubError ? "border-danger-foreground" : "border-transparent",
            )}
          >
            <PairingInputRow
              label={gt("Address")}
              keyboardType="url"
              placeholder="192.168.1.100:3773"
              value={props.hostInput}
              onFocus={props.onFocusHubInput}
              onChangeText={props.onChangeHost}
            />
            <View className="ml-4 border-t border-border-subtle" />
            <PairingInputRow
              label={gt("Code")}
              placeholder={gt("Pairing code")}
              returnKeyType="go"
              value={props.codeInput}
              onFocus={props.onFocusHubInput}
              onChangeText={props.onChangeCode}
              onSubmitEditing={() => {
                if (!props.hubSubmitDisabled) props.onSubmitHub();
              }}
            />
          </View>
          <View collapsable={false} className="px-1">
            <ManualSubmitButton
              label={props.isSubmitting ? gt("Connecting") : gt("Connect")}
              disabled={props.hubSubmitDisabled}
              onPress={props.onSubmitHub}
            />
          </View>
          <Text className="px-4 text-sm leading-normal text-foreground-muted">
            {gt(
              "For machines on your local network or tailnet. The machine keeps its own provider credentials.",
            )}
          </Text>
          <Text className="px-4 text-sm leading-normal text-foreground-muted">
            {gt(
              "Address and code pair a GOAT 1 hub. A GOAT 2 computer pairs with its QR code or pairing link.",
            )}
          </Text>
        </View>
      ) : null}
    </View>
  );
}
