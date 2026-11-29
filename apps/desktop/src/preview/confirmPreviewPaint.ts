// GOAT v1 apps/desktop/src/preview/confirmPreviewPaint.ts:1-37 @ 916b5ccc1b2, adapted to a plain promise: the
// same commands, world name, two-rAF probe and 1 s deadline; after the deadline no further command is issued
// (v1's abort signal) and the answer is false.
import type { PreviewPort } from "./previewPort.ts";

const PAINT_TIMEOUT_MS = 1_000;

export const confirmPreviewPaint = (
  debuggee: Pick<Electron.Debugger, "sendCommand"> | undefined,
  timers: Pick<PreviewPort, "setTimeout" | "clearTimeout">,
): Promise<boolean> => {
  if (!debuggee) return Promise.resolve(false);
  let expired = false;
  const throwIfExpired = () => {
    if (expired) throw new Error("paint confirmation deadline passed");
  };
  const confirm = async (): Promise<boolean> => {
    try {
      const tree = (await debuggee.sendCommand("Page.getFrameTree")) as
        | { frameTree?: { frame?: { id?: unknown } } }
        | undefined;
      throwIfExpired();
      const frameId = tree?.frameTree?.frame?.id;
      if (typeof frameId !== "string") return false;
      const world = (await debuggee.sendCommand("Page.createIsolatedWorld", {
        frameId,
        worldName: "goat-preview-still-image",
      })) as { executionContextId?: unknown } | undefined;
      throwIfExpired();
      if (typeof world?.executionContextId !== "number") return false;
      const response = (await debuggee.sendCommand("Runtime.evaluate", {
        expression: `new Promise(resolve => { let frame; const timer = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, ${PAINT_TIMEOUT_MS}); frame = requestAnimationFrame(() => { frame = requestAnimationFrame(() => { clearTimeout(timer); resolve(true); }); }); })`,
        contextId: world.executionContextId,
        awaitPromise: true,
        returnByValue: true,
      })) as { result?: { value?: unknown }; exceptionDetails?: unknown } | undefined;
      throwIfExpired();
      return !response?.exceptionDetails && response?.result?.value === true;
    } catch {
      return false;
    }
  };
  return new Promise<boolean>((resolve) => {
    const timer = timers.setTimeout(() => {
      expired = true;
      resolve(false);
    }, PAINT_TIMEOUT_MS);
    void confirm().then((confirmed) => {
      if (expired) return;
      timers.clearTimeout(timer);
      resolve(confirmed);
    });
  });
};
