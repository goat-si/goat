import type { EmulatedViewport } from "../screen/ScreenTabEmulate.ts";
import type { PreviewPort } from "./previewPort.ts";

interface PixelSize {
  readonly width: number;
  readonly height: number;
}

export interface CaptureClip {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly scale: number;
}

interface LayoutMetrics {
  readonly cssContentSize?: { width: number; height: number; x: number; y: number };
  readonly cssLayoutViewport?: { pageX: number; pageY: number };
  readonly cssVisualViewport?: { pageX: number; pageY: number; offsetX?: number; offsetY?: number; scale: number };
}

/**
 * Whether the document begins left of or above the place where its scroll offset is 0, as a wide page does that reads
 * from right to left. Chrome moves its elements while it takes a full-page picture, so masks cannot be placed there.
 */
export function startsBeforeOrigin(raw: unknown): boolean {
  const { cssLayoutViewport: layout, cssVisualViewport: visual } = (raw ?? {}) as LayoutMetrics;
  // The layout viewport is reported in whole pixels, so less than one is only rounding.
  return !!layout && !!visual && (Math.abs(layout.pageX - visual.pageX) > 1 || Math.abs(layout.pageY - visual.pageY) > 1);
}

// Use page coordinates on the redacted CDP surface. A guest's compositor bounds
// can be smaller than an emulated desktop or wider than an emulated phone.
export function screenshotClip(raw: unknown, viewport: EmulatedViewport | undefined, fullPage: boolean): CaptureClip {
  const metrics = raw as LayoutMetrics | null;
  const visual = metrics?.cssVisualViewport;
  if (!visual || !Number.isFinite(visual.scale) || visual.scale <= 0 || !Number.isFinite(visual.pageX) ||
      !Number.isFinite(visual.pageY) || visual.offsetX || visual.offsetY) {
    throw new Error("Cannot verify screenshot viewport");
  }
  if (fullPage) {
    const doc = metrics?.cssContentSize;
    if (!doc || doc.x !== 0 || doc.y !== 0 ||
        !Number.isFinite(doc.width) || !Number.isFinite(doc.height) || doc.width <= 0 || doc.height <= 0) {
      throw new Error("Full-page capture requires a document at its origin");
    }
    return { x: 0, y: 0, width: Math.ceil(doc.width), height: Math.ceil(doc.height), scale: 1 };
  }
  if (!viewport) throw new Error("Missing screenshot viewport");
  const scale = visual.scale;
  return { x: visual.pageX, y: visual.pageY, width: viewport.width / scale, height: viewport.height / scale, scale };
}

const VIEWPORT_TIMEOUT_MS = 1_000;

/** The viewport of the page in device and in CSS pixels, scrollbars included, or null when the page does not say in time. */
async function pageViewport(
  debuggee: Pick<Electron.Debugger, "sendCommand">,
  timers: Pick<PreviewPort, "setTimeout" | "clearTimeout">,
): Promise<{ readonly width: number; readonly height: number; readonly ratio: number; readonly css: PixelSize } | null> {
  const read = async () => {
    const tree = (await debuggee.sendCommand("Page.getFrameTree")) as { frameTree?: { frame?: { id?: unknown } } } | undefined;
    const frameId = tree?.frameTree?.frame?.id;
    if (typeof frameId !== "string") return null;
    const world = (await debuggee.sendCommand("Page.createIsolatedWorld", { frameId, worldName: "goat-preview-still-image" })) as
      | { executionContextId?: unknown }
      | undefined;
    if (typeof world?.executionContextId !== "number") return null;
    const reply = (await debuggee.sendCommand("Runtime.evaluate", {
      // A page zoomed out to fit counts more CSS pixels than the screen shows; zooming in leaves innerWidth as it was.
      expression: "[innerWidth, innerHeight, devicePixelRatio, Math.min(1, visualViewport.scale)]",
      contextId: world.executionContextId,
      returnByValue: true,
    })) as { result?: { value?: unknown } } | undefined;
    const size: unknown = reply?.result?.value;
    if (!Array.isArray(size) || size.length !== 4 || !size.every((n) => typeof n === "number" && Number.isFinite(n) && n > 0)) return null;
    const [width, height, ratio, scale] = size as [number, number, number, number];
    return { width: width * ratio * scale, height: height * ratio * scale, ratio, css: { width, height } };
  };
  let timer: unknown;
  const expired = new Promise<null>((resolve) => {
    timer = timers.setTimeout(() => resolve(null), VIEWPORT_TIMEOUT_MS);
  });
  return Promise.race([read().catch(() => null), expired]).finally(() => timers.clearTimeout(timer));
}

/**
 * Whether a picture of the guest's surface shows another area than the page's viewport. An emulated viewport is painted
 * from the surface's top left: a larger surface leaves blank strips beside it and a smaller one cuts it. Undefined when
 * the page does not say its size: masks cannot be placed on that picture.
 */
export async function surfaceMissesViewport(
  debuggee: Pick<Electron.Debugger, "sendCommand">,
  timers: Pick<PreviewPort, "setTimeout" | "clearTimeout">,
  size: PixelSize | undefined,
  encodedSize: () => PixelSize | null,
): Promise<boolean | undefined> {
  const viewport = await pageViewport(debuggee, timers);
  if (!viewport) return undefined;
  // innerWidth and innerHeight are whole CSS pixels, so each may be off by one of them.
  const slack = Math.ceil(viewport.ratio) + 1;
  const shows = (picture: PixelSize | null | undefined) =>
    !!picture && Math.abs(picture.width - viewport.width) <= slack && Math.abs(picture.height - viewport.height) <= slack;
  // getSize may count DIPs; the PNG header settles it before the picture is taken again.
  return !shows(size) && !shows(encodedSize());
}

/**
 * The CSS size of the area a surface picture shows. The layout viewport leaves out scrollbars that the picture shows, so
 * it stands in only when the page does not answer and no mask is placed by it.
 */
export async function surfaceCssSize(
  debuggee: Pick<Electron.Debugger, "sendCommand">,
  timers: Pick<PreviewPort, "setTimeout" | "clearTimeout">,
  layout: { readonly clientWidth?: number; readonly clientHeight?: number } | undefined,
  placesMasks: boolean,
): Promise<{ readonly width: number | undefined; readonly height: number | undefined }> {
  const viewport = await pageViewport(debuggee, timers);
  if (viewport) return viewport.css;
  const known = (size: number | undefined) => (!placesMasks && typeof size === "number" && size > 0 ? size : undefined);
  return { width: known(layout?.clientWidth), height: known(layout?.clientHeight) };
}
