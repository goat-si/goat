import { SymbolView, type AppSymbolName } from "./AppSymbol";
import { Pressable } from "react-native";
import { AppActivityIndicator } from "./AppActivityIndicator";
import { AppText } from "./AppText";
import { cn } from "../../lib/cn";

export interface ButtonProps {
  readonly label: string;
  readonly accessibilityLabel?: string;
  readonly icon?: AppSymbolName;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly accessibilityHint?: string;
  readonly loading?: boolean;
  readonly tone?: "primary" | "secondary" | "danger" | "text" | "contrast";
  readonly fullWidth?: boolean;
  /** Narrower side padding, for a row of several buttons that should share one line. */
  readonly compact?: boolean;
  /** For a button that picks one option of several, so assistive technology announces the choice. */
  readonly selected?: boolean;
}

const TONE_CLASS_NAMES = {
  contrast: ["bg-foreground", "text-screen"],
  primary: ["bg-primary", "text-primary-foreground"],
  secondary: ["bg-secondary", "text-secondary-foreground"],
  danger: ["bg-danger", "text-danger-foreground"],
  text: ["bg-transparent", "text-primary-text"],
} as const;

const TONE_LABEL_WEIGHT = {
  contrast: "font-goat-semibold",
  primary: "font-goat-semibold",
  secondary: "font-goat-medium",
  danger: "font-goat-semibold",
  text: "font-goat-medium",
} as const;

export function Button(props: ButtonProps) {
  const tone = props.tone ?? "secondary";
  const [containerClassName, labelClassName] = TONE_CLASS_NAMES[tone];
  const disabled = Boolean(props.disabled || props.loading);
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      accessibilityHint={props.accessibilityHint}
      accessibilityState={{ disabled, busy: Boolean(props.loading), selected: props.selected }}
      disabled={disabled}
      onPress={props.onPress}
      className={cn(
        "min-h-12 flex-row items-center justify-center gap-2 rounded-full active:opacity-70",
        props.compact ? "px-4" : "px-6",
        props.fullWidth ? "w-full" : "self-start",
        disabled ? "bg-subtle-strong" : containerClassName,
      )}
    >
      {props.loading ? (
        <AppActivityIndicator colorClassName="accent-foreground-muted" />
      ) : props.icon ? (
        <SymbolView
          name={props.icon}
          size={18}
          tintColorClassName={
            disabled ? "accent-foreground-muted" : labelClassName.replace("text-", "accent-")
          }
        />
      ) : null}
      <AppText
        className={cn(
          "min-w-0 shrink text-center",
          TONE_LABEL_WEIGHT[tone],
          disabled ? "text-foreground-muted" : labelClassName,
        )}
      >
        {props.label}
      </AppText>
    </Pressable>
  );
}
