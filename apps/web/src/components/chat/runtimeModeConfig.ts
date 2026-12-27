import { msg } from "gt-react";
import type { RuntimeMode } from "@goat2/contracts";
import {
  type IconComponent,
  LockIcon,
  PenLineIcon,
  ShieldAlertIcon,
  SlidersHorizontalIcon,
} from "~/components/solar";

export const runtimeModeConfig: Record<
  RuntimeMode,
  { label: string; description: string; icon: IconComponent }
> = {
  "approval-required": {
    label: msg("Supervised"),
    description: msg("Ask before commands and file changes."),
    icon: LockIcon,
  },
  "auto-accept-edits": {
    label: msg("Auto-accept edits"),
    description: msg("Auto-approve edits, ask before other actions."),
    icon: PenLineIcon,
  },
  auto: {
    label: msg("Auto"),
    description: msg("Supported providers approve routine actions; others still ask."),
    icon: SlidersHorizontalIcon,
  },
  "full-access": {
    label: msg("Full access"),
    description: msg("Allow commands and edits without prompts."),
    icon: ShieldAlertIcon,
  },
};

export const runtimeModeOptions = Object.keys(runtimeModeConfig) as RuntimeMode[];

const options = runtimeModeOptions.map((mode) => ({ mode, ...runtimeModeConfig[mode] }));

function getCompatibleRuntimeModeOptions(supported: readonly RuntimeMode[] | undefined) {
  return supported?.length ? options.filter(({ mode }) => supported.includes(mode)) : options;
}

export function resolveCompatibleRuntimeMode(
  runtimeMode: RuntimeMode,
  supported: readonly RuntimeMode[] | undefined,
) {
  const compatibleOptions = getCompatibleRuntimeModeOptions(supported);
  const mode = compatibleOptions.some((option) => option.mode === runtimeMode)
    ? runtimeMode
    : (compatibleOptions[0]?.mode ?? runtimeMode);
  return { options: compatibleOptions, mode };
}

