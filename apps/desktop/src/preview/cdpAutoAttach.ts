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

// Explicitly exclude worklets to avoid deadlocking AudioWorklet.addModule() during auto-attach.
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

// Immediately resume and detach any worklet Chromium attaches anyway.
export function isWorkletTargetType(targetType: string | undefined): boolean {
  if (typeof targetType !== "string") return false;
  const normalized = targetType.toLowerCase();
  return normalized === "worklet" || normalized.endsWith("_worklet") || normalized.includes("worklet");
}
