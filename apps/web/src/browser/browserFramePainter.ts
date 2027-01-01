import type { LiveViewControlState, PreviewFrameMime } from "@goat2/contracts-rs";
import { mapClientPointToLiveViewport } from "./remoteBrowserInput";

type Viewport = Pick<LiveViewControlState, "viewportWidth" | "viewportHeight">;
type Picture = Viewport & {
  width: number;
  height: number;
  mime: PreviewFrameMime;
  data: string | Uint8Array;
  capturedAt?: number | undefined;
  ageMs?: number | undefined;
};

interface MountOptions {
  readonly imgClassName?: string | undefined;
}

const DEFAULT_IMG_CLASS = "h-full w-full select-none object-contain";

function viewportOf(source: Viewport | null) {
  if (!source?.viewportWidth || !source.viewportHeight) return null;
  return { width: source.viewportWidth, height: source.viewportHeight };
}

function release(image: HTMLImageElement | null) {
  const src = image?.getAttribute("src");
  if (src?.startsWith("blob:")) URL.revokeObjectURL(src);
}

function hasNonEmptyPayload(data: string | Uint8Array): boolean {
  return typeof data === "string" ? data.length > 0 : data.byteLength > 0;
}

async function decode(image: HTMLImageElement, frame: Picture): Promise<void> {
  image.decoding = "async";
  const src = typeof frame.data === "string"
    ? `data:${frame.mime};base64,${frame.data}`
    : URL.createObjectURL(new Blob([frame.data.slice()], { type: frame.mime }));
  if (typeof image.decode === "function") {
    image.src = src;
    return image.decode();
  }
  return new Promise((resolve, reject) => {
    image.onload = () => resolve();
    image.onerror = reject;
    image.src = src;
  });
}

// React mounts the first decoded image and updates the cursor box on resize. Same-size
// pictures replace the image and its input mapping together without a React commit.
function createDisplay(width: number, height: number, streamReady: () => boolean) {
  let image: HTMLImageElement | null = null;
  let control: ReturnType<typeof viewportOf> = null;
  let viewport: ReturnType<typeof viewportOf> = null;
  let container: HTMLElement | null = null;
  let imgClassName = DEFAULT_IMG_CLASS;
  let capturedAt: number | undefined;
  let ageMs: number | undefined;
  let interrupted = false;
  const interruptedListeners = new Set<() => void>();
  const display = {
    type: "frame" as const,
    width,
    height,
    streamReady,
    ready: () => image !== null && container !== null && !interrupted,
    getSrc: () => image?.getAttribute("src") ?? null,
    getViewport: () => viewport,
    getCapturedAt: () => capturedAt,
    getAgeMs: () => ageMs,
    onInterrupted(listener: () => void) {
      interruptedListeners.add(listener);
      return () => {
        interruptedListeners.delete(listener);
      };
    },
    mount(node: HTMLElement | null, alt: string, fallback: Viewport | null, options?: MountOptions) {
      container = node;
      imgClassName = options?.imgClassName ?? DEFAULT_IMG_CLASS;
      if (!node || !image) return;
      control = viewportOf(fallback);
      // A late takeover may supply missing CSS dimensions once. Later control updates
      // belong to the next picture, never to pixels already mapped to a viewport.
      viewport ??= control;
      image.alt = alt;
      image.className = imgClassName;
      if (image.parentNode !== node) node.replaceChildren(image);
    },
    point(x: number, y: number, clampToImage: boolean) {
      if (!image) return null;
      return mapClientPointToLiveViewport(
        image.getBoundingClientRect(),
        x,
        y,
        width,
        height,
        viewport?.width ?? width,
        viewport?.height ?? height,
        { clampToImage },
      );
    },
  };
  return {
    display,
    show(next: HTMLImageElement, frame: Picture) {
      next.width = width;
      next.height = height;
      next.draggable = false;
      next.dataset.remoteBrowserFrame = "";
      next.dataset.liveFrame = "true";
      next.className = imgClassName;
      next.alt = image?.alt ?? "";
      viewport = viewportOf(frame) ?? control;
      capturedAt = frame.capturedAt;
      ageMs = frame.ageMs;
      interrupted = false;
      container?.replaceChildren(next);
      release(image);
      image = next;
    },
    interrupt() {
      interrupted = true;
      for (const listener of interruptedListeners) listener();
    },
    clear() {
      interrupted = true;
      interruptedListeners.clear();
      image?.remove();
      release(image);
      image = null;
    },
  };
}

export type PresentedFrame = ReturnType<typeof createDisplay>["display"];

// GOAT 1 serverBrowserStream.ts:513-563. Only the waiting slot can be superseded.
export function createBrowserFramePainter(publish: (frame: PresentedFrame) => void) {
  let generation = 0;
  let current: ReturnType<typeof createDisplay> | null = null;
  let decoding: HTMLImageElement | null = null;
  let waiting: Picture | null = null;
  function paint(frame: Picture) {
    if (frame.mime !== "image/jpeg" && frame.mime !== "image/webp") return;
    // Non-blank first-frame gate: ignore empty or zero-dimension frames before decoding.
    if (frame.width <= 0 || frame.height <= 0 || !hasNonEmptyPayload(frame.data)) return;
    if (decoding) {
      waiting = frame;
      return;
    }
    const image = new Image();
    decoding = image;
    const finish = (ok: boolean) => {
      if (decoding !== image) return;
      decoding = null;
      const decodedBlank = ok && image.complete && (image.naturalWidth === 0 || image.naturalHeight === 0);
      if (!ok || decodedBlank) {
        release(image);
      } else if (current?.display.width === frame.width && current.display.height === frame.height) {
        current.show(image, frame);
      } else {
        const previous = current;
        const started = generation;
        const streamReady = () => started === generation && current?.display.ready() === true;
        current = createDisplay(frame.width, frame.height, streamReady);
        current.show(image, frame);
        publish(current.display);
        previous?.clear();
      }
      const next = waiting;
      waiting = null;
      if (next) paint(next);
    };
    void decode(image, frame).then(() => finish(true), () => finish(false));
  }
  return {
    paint,
    hasFrame() {
      return current !== null;
    },
    markInterrupted() {
      generation++;
      current?.interrupt();
    },
    clear() {
      generation++;
      waiting = null;
      release(decoding);
      decoding = null;
      current?.clear();
      current = null;
    },
  };
}
