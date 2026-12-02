import { msg } from "gt-react";
import type { KeybindingCommand, ResolvedKeybindingsConfig } from "@goat/contracts";
import type { UsageChartMetric } from "./UsageProviderChart";
import { resolveShortcutCommand, type ShortcutEventLike } from "../../keybindings";

export type UsageMetric = UsageChartMetric | "limits";
export const METRIC_OPTIONS = [
  { value: "cost", label: msg("Cost"), command: "usage.cost" },
  { value: "tokens", label: msg("Tokens"), command: "usage.tokens" },
  { value: "limits", label: msg("Limits"), command: "usage.limits" },
] as const satisfies readonly {
  value: UsageMetric;
  label: string;
  command: KeybindingCommand;
}[];

export const WINDOW_OPTIONS = [
  { days: 1, label: msg("Past 24h"), command: "usage.period.day" },
  { days: 7, label: msg("7 days"), command: "usage.period.week" },
  { days: 30, label: msg("30 days"), command: "usage.period.month" },
  { days: 90, label: msg("90 days"), command: "usage.period.quarter" },
] as const;

function resolveUsageShortcut(
  event: ShortcutEventLike & { target: EventTarget | null },
  keybindings: ResolvedKeybindingsConfig,
) {
  const target = event.target;
  if (
    target instanceof HTMLElement &&
    (target.tagName === "INPUT" ||
      target.tagName === "TEXTAREA" ||
      target.tagName === "SELECT" ||
      target.isContentEditable ||
      target.closest(
        '[role="dialog"]:not([data-app-modal]), [aria-modal="true"]:not([data-app-modal]), [data-slot$="popup"]:not([data-app-modal])',
      ))
  ) {
    return null;
  }

  return resolveShortcutCommand(event, keybindings, {
    context: { usagePageOpen: true },
  });
}

export type UsageShortcutAction =
  | { readonly type: "close" }
  | { readonly type: "metric"; readonly value: UsageMetric }
  | { readonly type: "window"; readonly days: (typeof WINDOW_OPTIONS)[number]["days"] };

export function resolveUsageShortcutAction(
  event: ShortcutEventLike & { target: EventTarget | null },
  keybindings: ResolvedKeybindingsConfig,
): UsageShortcutAction | null {
  const command = resolveUsageShortcut(event, keybindings);
  if (command === "usage.open") return { type: "close" };
  const metricOption = METRIC_OPTIONS.find((option) => option.command === command);
  if (metricOption) return { type: "metric", value: metricOption.value };
  const periodOption = WINDOW_OPTIONS.find((option) => option.command === command);
  if (periodOption) return { type: "window", days: periodOption.days };
  return null;
}
