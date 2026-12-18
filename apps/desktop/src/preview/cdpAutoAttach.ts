export interface CdpAutoAttachFilterEntry {
  readonly type?: string;
  readonly exclude?: boolean;
}

export interface CdpAutoAttachParams extends Record<string, unknown> {
  readonly autoAttach: boolean;
  readonly waitForDebuggerOnStart: boolean;
  readonly flatten: boolean;
  readonly filter: ReadonlyArray<CdpAutoAttachFilterEntry>;
}

/**
 * Explicit `worklet` rule prevents Chromium `AudioWorklet.addModule()` deadlocks when
 * `Target.setAutoAttach` is active on a guest WebContents.
 */
export const WORKLET_SAFE_AUTO_ATTACH_FILTER: ReadonlyArray<CdpAutoAttachFilterEntry> = [
  { type: "iframe", exclude: false },
  { type: "worklet", exclude: true },
  { exclude: true },
];

export function buildWorkletSafeAutoAttach(waitForDebuggerOnStart: boolean): CdpAutoAttachParams {
  return {
    autoAttach: true,
    waitForDebuggerOnStart,
    flatten: true,
    filter: WORKLET_SAFE_AUTO_ATTACH_FILTER,
  };
}

/**
 * True for target types (including AudioWorklet / worklets) that must be immediately resumed
 * (`Runtime.runIfWaitingForDebugger`) and detached if Chromium still auto-attaches them.
 */
export function isWorkletTargetType(targetType: string | undefined): boolean {
  if (typeof targetType !== "string") return false;
  const normalized = targetType.toLowerCase();
  return normalized === "worklet" || normalized.endsWith("_worklet") || normalized.includes("worklet");
}
