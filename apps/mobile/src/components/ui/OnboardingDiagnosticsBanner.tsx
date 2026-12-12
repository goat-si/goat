import {
  classifyOnboardingError,
  formatOnboardingDiagnostics,
  type OnboardingDiagnosticStage,
} from "@goat2/client";
import { useEffect, useState } from "react";
import { AccessibilityInfo, Platform, Pressable, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { SymbolView } from "./AppSymbol";
import { AppText as Text } from "./AppText";
import { localizedOnboardingErrorCopy } from "./onboardingErrorCopy";

export interface OnboardingDiagnosticsBannerProps {
  readonly error: unknown;
  readonly stage: OnboardingDiagnosticStage;
  readonly appVersion?: string;
  readonly onRetry?: () => void;
  readonly context?: Readonly<Record<string, string | number | boolean | null | undefined>>;
}

function mobilePlatform(): "ios" | "android" {
  return Platform.OS === "android" ? "android" : "ios";
}

export function OnboardingDiagnosticsBanner(props: OnboardingDiagnosticsBannerProps) {
  const gt = useSafeGT();
  const [expanded, setExpanded] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied" | "failed">("idle");

  const platform = mobilePlatform();
  const classified = classifyOnboardingError(props.error, {
    platform,
    stage: props.stage,
  });
  const machine = typeof props.context?.machine === "string" ? props.context.machine : undefined;
  const copy = localizedOnboardingErrorCopy(classified.code, gt, { machine });
  const showRawInline = classified.code === "unknown" && classified.redactedDetail.length > 0;

  useEffect(() => {
    if (Platform.OS === "ios") {
      AccessibilityInfo.announceForAccessibility(`${copy.title}. ${copy.guidance}`);
    }
  }, [copy.title, copy.guidance]);

  const handleCopy = async () => {
    const payload = formatOnboardingDiagnostics({
      error: props.error,
      surface: "mobile",
      stage: props.stage,
      appVersion: props.appVersion,
      platform,
      context: props.context,
    });
    const ok = await tryCopyTextWithHaptic(payload, { target: "onboarding-diagnostics" });
    setCopyStatus(ok ? "copied" : "failed");
    if (Platform.OS === "ios") {
      AccessibilityInfo.announceForAccessibility(
        ok ? gt("Diagnostics copied") : gt("Could not copy diagnostics"),
      );
    }
  };

  return (
    <View
      accessibilityRole="summary"
      className="gap-2.5 rounded-2xl border border-danger-border bg-card px-4 py-3.5"
    >
      <View className="flex-row items-start gap-2.5">
        <View className="pt-0.5">
          <SymbolView
            name="exclamationmark.circle"
            size={16}
            tintColorClassName="accent-danger-foreground"
            type="monochrome"
          />
        </View>
        <View className="min-w-0 flex-1 gap-1">
          <Text
            accessibilityLiveRegion="polite"
            className="text-sm font-goat-semibold text-danger-foreground"
          >
            {copy.title}
          </Text>
          <Text className="text-xs leading-4 text-foreground-muted">
            {showRawInline ? classified.redactedDetail : copy.guidance}
          </Text>
        </View>
      </View>

      <View className="flex-row flex-wrap items-center gap-2">
        {props.onRetry && classified.retryable ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Try again")}
            onPress={props.onRetry}
            className="min-h-11 flex-row items-center gap-1.5 rounded-xl border border-border bg-grouped-card px-3.5 py-2 active:opacity-70"
          >
            <SymbolView
              name="arrow.clockwise"
              size={14}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
            <Text className="text-xs font-goat-medium text-foreground">{gt("Try again")}</Text>
          </Pressable>
        ) : null}

        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Copy diagnostics")}
          onPress={() => void handleCopy()}
          className="min-h-11 flex-row items-center gap-1.5 rounded-xl border border-border bg-grouped-card px-3.5 py-2 active:opacity-70"
        >
          <SymbolView
            name="doc.on.doc"
            size={14}
            tintColorClassName="accent-foreground"
            type="monochrome"
          />
          <Text className="text-xs font-goat-medium text-foreground">
            {copyStatus === "copied" ? gt("Diagnostics copied") : gt("Copy diagnostics")}
          </Text>
        </Pressable>

        {classified.redactedDetail.length > 0 ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={
              expanded ? gt("Hide technical details") : gt("Technical details")
            }
            accessibilityState={{ expanded }}
            onPress={() => setExpanded((prev) => !prev)}
            className="min-h-11 flex-row items-center gap-1 rounded-xl px-2.5 py-2 active:opacity-70"
          >
            <Text className="text-xs font-goat-medium text-foreground-muted">
              {expanded ? gt("Hide technical details") : gt("Technical details")}
            </Text>
            <SymbolView
              name={expanded ? "chevron.up" : "chevron.down"}
              size={12}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
          </Pressable>
        ) : null}
      </View>

      {copyStatus === "failed" ? (
        <Text accessibilityLiveRegion="polite" className="text-xs text-danger-foreground">
          {gt("Could not copy diagnostics")}
        </Text>
      ) : null}

      {expanded && classified.redactedDetail.length > 0 ? (
        <View className="rounded-xl border border-border bg-screen px-3 py-2.5">
          <Text selectable className="font-mono text-xs text-foreground-muted">
            {classified.redactedDetail}
          </Text>
        </View>
      ) : null}
    </View>
  );
}
