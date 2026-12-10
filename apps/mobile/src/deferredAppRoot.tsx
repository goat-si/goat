import { useEffect, useState, type ComponentType } from "react";

export interface DeferredAppRootOptions<THandle = number> {
  readonly loadApp: () => ComponentType;
  readonly schedule?: (callback: () => void) => THandle;
  readonly cancel?: (handle: THandle) => void;
}

type FrameHandle =
  | { readonly kind: "raf"; readonly id: number }
  | { readonly kind: "timeout"; readonly id: ReturnType<typeof setTimeout> };

function scheduleAfterFirstFrame(callback: () => void): FrameHandle {
  if (typeof globalThis.requestAnimationFrame === "function") {
    return { kind: "raf", id: globalThis.requestAnimationFrame(callback) };
  }
  return { kind: "timeout", id: setTimeout(callback, 0) };
}

function cancelScheduledFrame(handle: FrameHandle): void {
  if (handle.kind === "raf") {
    if (typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(handle.id);
    }
    return;
  }
  clearTimeout(handle.id);
}

/**
 * Registers a lightweight Frame-0 root shell so React Native / Hermes can register the root view
 * and commit the initial native frame (under the held native splash screen) before evaluating the
 * full App module graph.
 */
export function createDeferredAppRoot<THandle = FrameHandle>(
  options: DeferredAppRootOptions<THandle>,
): ComponentType {
  const { loadApp, schedule, cancel } = options;

  function DeferredAppRoot() {
    const [LoadedApp, setLoadedApp] = useState<ComponentType | null>(null);

    useEffect(() => {
      if (LoadedApp !== null) return;
      let cancelled = false;
      const run = () => {
        if (cancelled) return;
        const ResolvedApp = loadApp();
        if (!cancelled) {
          setLoadedApp(() => ResolvedApp);
        }
      };

      if (schedule) {
        const handle = schedule(run);
        return () => {
          cancelled = true;
          cancel?.(handle);
        };
      }

      const handle = scheduleAfterFirstFrame(run);
      return () => {
        cancelled = true;
        cancelScheduledFrame(handle);
      };
    }, [LoadedApp]);

    return LoadedApp === null ? null : <LoadedApp />;
  }

  DeferredAppRoot.displayName = "DeferredAppRoot";
  return DeferredAppRoot;
}
