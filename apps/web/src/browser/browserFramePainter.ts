import type { LiveViewControlState, PreviewFrameMime } from "@goat2/contracts-rs";
import { mapClientPointToLiveViewport } from "./remoteBrowserInput";

type Viewport = Pick<LiveViewControlState, "viewportWidth" | "viewportHeight">;
type Picture = Viewport & {
  width: number;
  height: number;
  mime: PreviewFrameMime;
  data: string | Uint8Array;
};

function viewportOf(source: Viewport | null) {
  if (!source?.viewportWidth || !source.viewportHeight) return null;
  return { width: source.viewportWidth, height: source.viewportHeight };
}

function release(image: HTMLImageElement | null) {
  const src = image?.getAttribute("src");
  if (src?.startsWith("blob:")) URL.revokeObjectURL(src);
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
  const display = {
    type: "frame" as const,
    width,
    height,
    streamReady,
    ready: () => image !== null && container !== null,
    mount(node: HTMLElement | null, alt: string, fallback: Viewport | null) {
      container = node;
      if (!node || !image) return;
      control = viewportOf(fallback);
      // A late takeover may supply missing CSS dimensions once. Later control updates
      // belong to the next picture, never to pixels already mapped to a viewport.
      viewport ??= control;
      image.alt = alt;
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
      next.className = "h-full w-full select-none object-contain";
      next.alt = image?.alt ?? "";
      viewport = viewportOf(frame) ?? control;
      container?.replaceChildren(next);
      release(image);
      image = next;
    },
    clear() {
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
    if (decoding) {
      waiting = frame;
      return;
    }
    const image = new Image();
    decoding = image;
    const finish = (ok: boolean) => {
      if (decoding !== image) return;
      decoding = null;
      if (!ok) {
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
