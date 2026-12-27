// The image compressor is its own chunk: it runs only once a person attaches an image.
import type { DeferredSurface } from "./deferredSurface.ts";

const load = () => import("./lib/imageCompression");

export const imageCompression: DeferredSurface & { readonly load: typeof load } = { load, preload: () => load().then(() => undefined) };
