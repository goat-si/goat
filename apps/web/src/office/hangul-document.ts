// One open Hangul document in its worker. rhwp parses it, lays it out and draws a page on an OffscreenCanvas, so nothing of the
// document becomes HTML or SVG in the page.
import { HwpDocument } from "@rhwp/core";
import * as Schema from "effect/Schema";
import { createPictureLedger } from "./hangulPictures";
import { officeImageBitmap } from "./image-bitmap";
import { PreviewError } from "./previewFailure";
import { maxImageSide, type VectorBitmap, type VectorRequest } from "./vector-pictures";
import { layerFont, type WordPageSize, type WordSpan } from "./word-protocol";

const MAX_PAGES = 1000;
const MAX_PAGE_PIXELS = 32 * 1024 * 1024;
/** rhwp never draws smaller than this, so a page this large could not be bounded by its scale. */
const MIN_SCALE = 0.25;

const PageInfo = Schema.fromJsonString(Schema.Struct({ width: Schema.Number, height: Schema.Number }));
const TextLayout = Schema.fromJsonString(
  Schema.Struct({
    runs: Schema.Array(
      Schema.Struct({
        text: Schema.String,
        x: Schema.Number,
        y: Schema.Number,
        w: Schema.Number,
        h: Schema.Number,
        fontSize: Schema.Number,
        secIdx: Schema.optional(Schema.Number),
        paraIdx: Schema.optional(Schema.Number),
        cellIdx: Schema.optional(Schema.Number),
        cellParaIdx: Schema.optional(Schema.Number),
      }),
    ),
  }),
);
const Placement = Schema.fromJsonString(
  Schema.Struct({
    left: Schema.Number,
    top: Schema.Number,
    width: Schema.Number,
    height: Schema.Number,
    matrix: Schema.Tuple([Schema.Number, Schema.Number, Schema.Number, Schema.Number, Schema.Number, Schema.Number]),
    dst: Schema.Tuple([Schema.Number, Schema.Number, Schema.Number, Schema.Number]),
    src: Schema.NullOr(Schema.Tuple([Schema.Number, Schema.Number, Schema.Number, Schema.Number])),
  }),
);
const ExternalImages = Schema.fromJsonString(Schema.Array(Schema.Struct({ loaded: Schema.Boolean })));
/** What a page still needs: key, type, bytes and where it goes. rhwp throws this list instead of an error. */
const MissingImages = Schema.Array(
  Schema.Tuple([Schema.String, Schema.String, Schema.instanceOf(Uint8Array), Schema.String]),
);

const decodePageInfo = Schema.decodeUnknownSync(PageInfo);
const decodeTextLayout = Schema.decodeUnknownSync(TextLayout);
const decodePlacement = Schema.decodeUnknownSync(Placement);
const decodeExternalImages = Schema.decodeUnknownSync(ExternalImages);
const isMissingImages = Schema.is(MissingImages);

/** rhwp reports failures as Korean text. Only its meaning goes to the window, never the text. */
export function hangulFailure(cause: unknown): PreviewError {
  const text = String(cause);
  if (/DRM|배포용 HWPX|지원하지 않는 암호화/.test(text)) return new PreviewError({ code: "hangul-protected" });
  if (text.includes("비밀번호가 필요한")) return new PreviewError({ code: "password-required" });
  if (text.includes("비밀번호가 일치하지 않")) return new PreviewError({ code: "password-incorrect" });
  return new PreviewError({ code: "hangul-invalid" });
}

let trapped = false;

/**
 * Every call into rhwp goes through here. One can end in a WebAssembly trap, whose text means nothing to a person. The engine's memory
 * is in an unknown state after that, so it is not called again.
 */
function engine<T>(call: () => T): T {
  if (trapped) throw new PreviewError({ code: "hangul-invalid" });
  try {
    return call();
  } catch (cause) {
    trapped ||= cause instanceof WebAssembly.RuntimeError;
    throw hangulFailure(cause);
  }
}

/**
 * rhwp replaces a section it cannot read with an empty one and says nothing, so its pages are blank. In a sound document every section
 * has a paragraph, also when the document is empty.
 */
const hasEmptySection = (document: HwpDocument, sections: number): boolean =>
  Array.from({ length: sections }, (_, index) => engine(() => document.getParagraphCount(index))).includes(0);

/** rhwp measures text through this global. It has to exist before a document opens. */
export function provideTextMeasure(): void {
  const context = new OffscreenCanvas(1, 1).getContext("2d");
  let current = "";
  (globalThis as { measureTextWidth?: (font: string, text: string) => number }).measureTextWidth = (font, text) => {
    if (!context) return 0;
    if (font !== current) {
      context.font = font;
      current = font;
    }
    return context.measureText(text).width;
  };
}

function open(bytes: Uint8Array, password: string | undefined): HwpDocument {
  return engine(() => (password === undefined ? new HwpDocument(bytes) : HwpDocument.openWithPassword(bytes, password)));
}

export function openHangulDocument(bytes: Uint8Array, password: string | undefined) {
  const document = open(bytes, password);
  const sections = engine(() => document.getSectionCount());
  // Without a section there is no page to show, and rhwp fails when it is asked for one.
  if (sections === 0) throw new PreviewError({ code: "hangul-damaged" });
  const count = engine(() => document.pageCount());
  if (count < 1) throw new PreviewError({ code: "hangul-invalid" });
  const pages = Array.from({ length: Math.min(count, MAX_PAGES) }, (_, index): WordPageSize => {
    const { width, height } = decodePageInfo(engine(() => document.getPageInfo(index)));
    if (!(width > 0 && height > 0 && width * height * MIN_SCALE ** 2 <= MAX_PAGE_PIXELS)) {
      throw new PreviewError({ code: "hangul-invalid" });
    }
    return { width, height, background: undefined };
  });
  const measure = new OffscreenCanvas(1, 1).getContext("2d");
  const surface = new OffscreenCanvas(1, 1);
  const pictures = createPictureLedger<typeof Placement.Type>((key) => engine(() => document.supplyViewportImage(key, null)));

  /** Hands rhwp a decoded picture. Without one its place stays blank and the viewer says that the preview is limited. */
  const supply = (key: string, bitmap: ImageBitmap | undefined) => {
    if (!bitmap) return pictures.skip(key);
    const placement = pictures.placement(key);
    if (!placement) return bitmap.close();
    const canvas = new OffscreenCanvas(Math.max(1, placement.width), Math.max(1, placement.height));
    const context = canvas.getContext("2d");
    if (context) {
      const [a, b, c, d, e, f] = placement.matrix;
      context.setTransform(a, b, c, d, e - placement.left, f - placement.top);
      const [x, y, width, height] = placement.dst;
      if (placement.src) context.drawImage(bitmap, ...placement.src, x, y, width, height);
      else context.drawImage(bitmap, x, y, width, height);
    }
    bitmap.close();
    engine(() => document.supplyViewportImage(key, canvas));
  };

  /** Draws the page, or answers the pictures rhwp cannot decode by itself. */
  const draw = (index: number, scale: number): typeof MissingImages.Type =>
    engine(() => {
      try {
        document.renderViewportPageToCanvas(index, surface, scale);
        return [];
      } catch (cause) {
        if (isMissingImages(cause)) return cause;
        throw cause;
      }
    });

  return {
    pages,
    truncated: count > pages.length,
    damaged: hasEmptySection(document, sections),
    linkedPictures: decodeExternalImages(engine(() => document.getExternalImageReferences())).some((image) => !image.loaded),
    async paint(
      index: number,
      requestedScale: number,
      signal: AbortSignal,
    ): Promise<{ readonly bitmap: ImageBitmap; readonly vectors: readonly VectorRequest[]; readonly limited: boolean } | undefined> {
      const page = pages[index];
      if (!page || signal.aborted) return undefined;
      const scale = Math.min(requestedScale, Math.sqrt(MAX_PAGE_PIXELS / (page.width * page.height)));
      pictures.begin(index, scale);

      /** The pictures that may be decoded, each with its size and its part of the budget. */
      const claimed = (missing: typeof MissingImages.Type) =>
        missing.flatMap(([key, type, data, where]) => {
          const placement = decodePlacement(where);
          const [a, b, c, d] = placement.matrix;
          // A cropped picture is measured in its own size, so it keeps that size.
          const size = placement.src
            ? undefined
            : {
                width: Math.min(maxImageSide, Math.max(1, placement.dst[2] * Math.hypot(a, b))),
                height: Math.min(maxImageSide, Math.max(1, placement.dst[3] * Math.hypot(c, d))),
              };
          const decoded = size ? size.width * size.height : maxImageSide ** 2;
          const pixels = Math.ceil(Math.max(decoded, Math.max(1, placement.width) * Math.max(1, placement.height)));
          return pictures.claim(index, key, placement, pixels, data.length) ? [{ key, type, data, size }] : [];
        });

      let wanted = claimed(draw(index, scale));
      const bitmaps = wanted.filter(({ type }) => type !== "image/svg+xml");
      if (bitmaps.length > 0) {
        for (const { key, type, data } of bitmaps) {
          if (signal.aborted) return undefined;
          supply(key, await officeImageBitmap(new Blob([new Uint8Array(data)], { type })).catch(() => undefined));
        }
        wanted = claimed(draw(index, scale));
      }
      // The rest needs an image element, which only the window has. It sends them back and asks for the page again.
      const vectors = wanted.map(
        ({ key, type, data, size }): VectorRequest => ({ asset: key, blob: new Blob([new Uint8Array(data)], { type }), size }),
      );
      if (vectors.length === 0) pictures.finish(index);
      return { bitmap: surface.transferToImageBitmap(), vectors, limited: pictures.limited() };
    },
    /** Takes the window's pictures. */
    vectors(decoded: readonly VectorBitmap[]) {
      for (const { asset, bitmap } of decoded) supply(asset, bitmap);
    },
    text(index: number): readonly WordSpan[] {
      const page = pages[index];
      if (!page || !measure) return [];
      const { runs } = decodeTextLayout(engine(() => document.getPageTextLayout(index)));
      return runs.flatMap((run, position): WordSpan[] => {
        if (run.text.length === 0) return [];
        measure.font = `${run.fontSize}px ${layerFont}`;
        const natural = measure.measureText(run.text).width;
        const next = runs[position + 1];
        const sameParagraph =
          next !== undefined &&
          next.secIdx === run.secIdx &&
          next.paraIdx === run.paraIdx &&
          next.cellIdx === run.cellIdx &&
          next.cellParaIdx === run.cellParaIdx;
        return [
          {
            text: run.text,
            left: run.x / page.width,
            top: run.y / page.height,
            size: run.fontSize / page.width,
            transform: natural > 0 && run.w > 0 ? `scaleX(${run.w / natural})` : "none",
            dir: "ltr",
            link: undefined,
            title: undefined,
            after: next === undefined || sameParagraph ? undefined : Math.abs(next.y - run.y) < 1 ? "tab" : "br",
          },
        ];
      });
    },
  };
}
