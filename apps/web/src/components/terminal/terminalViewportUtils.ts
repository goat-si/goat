import type { GhosttyTerminalSurfaceOptions } from "../../terminal/ghostty/surface";
import { TERMINAL_INPUT_BATCH_MS } from "../../terminal/terminalInputBatcher";

export function withLiveVisibility(
  visibleRef: { readonly current: boolean },
  options: Omit<GhosttyTerminalSurfaceOptions, "visible">,
): GhosttyTerminalSurfaceOptions {
  return {
    ...options,
    inputBatchMs: options.inputBatchMs ?? TERMINAL_INPUT_BATCH_MS,
    get visible() {
      return visibleRef.current;
    },
  };
}

export function runtimeEnvSignature(runtimeEnv: Record<string, string> | undefined): string {
  if (!runtimeEnv) return "";
  return JSON.stringify(
    Object.entries(runtimeEnv)
      .filter(([key, value]) => key.length > 0 && typeof value === "string")
      .sort(([leftKey], [rightKey]) => leftKey.localeCompare(rightKey)),
  );
}
