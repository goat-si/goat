// The Hangul engine's worker. It answers the calls of the Word viewer, so both share pages, zoom, text layer and pictures.
// Import fonts FIRST so configureFontCdn({ baseUrl: false }) runs before a font loads.
import { loadFace } from "./fonts";
import { resolveScriptFallbackFace } from "@betteroffice/fonts";
import { assertOfficePackIntact, officePackBytes, useOfficePack } from "../office-pack/officePackFiles";
import { openHangulDocument, provideTextMeasure } from "./hangul-document";
import { startHangulEngine } from "./hangulEngine";
import type { WordMethods } from "./word-protocol";
import { serveWorker, Transfer } from "./worker-rpc";

let opened: ReturnType<typeof openHangulDocument> | undefined;

/** rhwp asks for these families when the document's own fonts are not installed. Bold is drawn from the regular faces. */
async function addFonts(): Promise<void> {
  if (!("fonts" in self)) return;
  const fonts = self.fonts as FontFaceSet;
  const sans = resolveScriptFallbackFace("cjk-kr", false, false);
  const faces = [
    new FontFace("Nanum Myeongjo", await officePackBytes("NanumMyeongjo_400Regular.ttf")),
    ...(sans ? [new FontFace("Noto Sans KR", await loadFace(sans))] : []),
  ];
  for (const face of await Promise.all(faces.map((entry) => entry.load()))) fonts.add(face);
}

serveWorker<WordMethods>({
  open: async (input) => {
    if (opened) throw new Error("The worker already holds a document");
    useOfficePack(input.pack);
    await Promise.all([officePackBytes("rhwp_bg.wasm").then(startHangulEngine), addFonts()]);
    provideTextMeasure();
    opened = openHangulDocument(new Uint8Array(input.bytes), input.password);
    const { pages, truncated, damaged, linkedPictures } = opened;
    return { pages, loading: false, truncated, damaged, linkedPictures };
  },
  layout: () => ({ done: true, pages: required().pages, kept: required().pages.map(() => true) }),
  paint: async (input, signal) => {
    const painted = await required().paint(input.index, input.scale * input.ratio, signal);
    return painted ? new Transfer(painted, [painted.bitmap]) : undefined;
  },
  vectors: (input) => {
    required().vectors(input);
    return undefined;
  },
  build: () => undefined,
  text: (input) => required().text(input.index),
  bookmark: () => undefined,
}, assertOfficePackIntact);

function required() {
  if (!opened) throw new Error("The worker holds no document");
  return opened;
}
