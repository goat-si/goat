import type { ProviderLocalPreset } from "@goat2/contracts";

export function localPresetDraft(preset: ProviderLocalPreset) {
  return {
    label: preset.label,
    config: { source: "local", commandPath: preset.command, commandArgs: [...preset.args] },
  };
}
