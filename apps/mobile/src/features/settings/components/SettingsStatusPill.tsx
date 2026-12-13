import { View } from "react-native";

import { AppText as Text } from "../../../components/ui/AppText";
import { cn } from "../../../lib/cn";

/**
 * Calm, neutral status pill aligned with FE-COLOR-RESTRAINT-01 and FE-TYPO-FLOOR-01 (>= 12px,
 * weights 500/600 only). Chromatic hue is strictly reserved for danger/needs-repair states.
 */
export function SettingsStatusPill(props: {
  readonly label: string;
  readonly tone?: "neutral" | "emphasis" | "danger";
}) {
  const tone = props.tone ?? "neutral";
  return (
    <View
      className={cn(
        "rounded-full px-2.5 py-1",
        tone === "danger"
          ? "border border-danger-border bg-danger"
          : tone === "emphasis"
            ? "bg-foreground"
            : "bg-subtle",
      )}
    >
      <Text
        textRole="caption"
        className={cn(
          "font-goat-medium",
          tone === "danger"
            ? "text-danger-foreground"
            : tone === "emphasis"
              ? "text-screen"
              : "text-foreground-muted",
        )}
      >
        {props.label}
      </Text>
    </View>
  );
}
