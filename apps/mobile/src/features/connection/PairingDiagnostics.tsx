import type { PairingDiagnosis, PairingDiagnosticStepState } from "@goat2/client-runtime/connection";
import { Linking, Platform, Pressable, View } from "react-native";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import {
  pairingDiagnosticsCopy,
  pairingDiagnosticsSuggestsIosLocalNetwork,
  pairingDiagnosticStepTitle,
} from "./pairingDiagnosticsCopy";

function stepStateAccessibilityLabel(state: PairingDiagnosticStepState, gt: SafeGTFn): string {
  switch (state) {
    case "passed":
      return gt("Passed");
    case "failed":
      return gt("Failed");
    case "unchecked":
      return gt("Not checked");
  }
}

export function PairingDiagnostics(props: {
  readonly diagnosis: PairingDiagnosis;
  readonly errorMessage: string;
}) {
  const gt = useSafeGT();
  const isIos = Platform.OS === "ios";
  const showLocalNetworkSettings = pairingDiagnosticsSuggestsIosLocalNetwork(props.diagnosis, isIos);

  return (
    <View
      collapsable={false}
      accessibilityLiveRegion="polite"
      className="overflow-hidden rounded-[26px] border-continuous bg-grouped-card"
    >
      {props.diagnosis.steps.map((step, index) => (
        <View key={step.id} collapsable={false}>
          {index > 0 ? <View className="ml-4 border-t border-border-subtle" /> : null}
          <View className="min-h-13 flex-row items-start gap-3 px-4 py-3">
            <SymbolView
              name={
                step.state === "passed"
                  ? "checkmark.circle.fill"
                  : step.state === "failed"
                    ? "xmark.circle.fill"
                    : "circle"
              }
              accessibilityLabel={stepStateAccessibilityLabel(step.state, gt)}
              size={22}
              tintColorClassName={
                step.state === "failed" ? "accent-danger-foreground" : "accent-icon-muted"
              }
              type="monochrome"
            />
            <View className="min-w-0 flex-1 gap-1.5">
              <Text className="text-base text-foreground">
                {pairingDiagnosticStepTitle(step.id, props.diagnosis.tailnet, gt)}
              </Text>
              {step.state === "failed" ? (
                <>
                  <Text className="text-sm leading-normal text-foreground-muted">
                    {pairingDiagnosticsCopy(props.diagnosis, props.errorMessage, gt, { isIos })}
                  </Text>
                  {showLocalNetworkSettings ? (
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={gt("Open Settings")}
                      onPress={() => void Linking.openSettings()}
                      className="mt-1 min-h-11 self-start items-center justify-center rounded-full bg-subtle-strong px-4 py-2 active:opacity-70"
                    >
                      <Text className="text-sm font-goat-medium text-foreground">
                        {gt("Open Settings")}
                      </Text>
                    </Pressable>
                  ) : null}
                </>
              ) : null}
            </View>
          </View>
        </View>
      ))}
    </View>
  );
}
