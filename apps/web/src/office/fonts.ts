// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { BundledFontProvider } from "@betteroffice/docx/layout";
import {
  configureFontCdn,
  loadBundledFontBytes,
  resolveBundledFamilyFace,
  resolveLastResortFace,
  resolveMetricCompatFace,
  resolveScriptFallbackFace,
  type BundledFontFace,
} from "@betteroffice/fonts";

// Every face loads from the app's own bundled assets, so no font request ever leaves the machine.
configureFontCdn({ baseUrl: false });

/** The faces Word substitutes for a document's fonts: metric-compatible first, then Word's fallbacks. */
export function wordFonts(): BundledFontProvider {
  const loader = (face: BundledFontFace | undefined) => (face ? () => loadFace(face) : undefined);

  return {
    resolve: (family, bold, italic) => loader(resolveMetricCompatFace(family, bold, italic)),
    resolveFamily: (family, bold, italic) => loader(resolveBundledFamilyFace(family, bold, italic)),
    resolveScriptFallback: (script, bold, italic) =>
      loader(resolveScriptFallbackFace(script, bold, italic)),
    resolveLastResort: (family, bold, italic) => () =>
      loadFace(resolveLastResortFace(family, bold, italic, "word")),
  };
}

/** The face PowerPoint draws a family with: its metric-compatible or bundled face, else PowerPoint's substitute. */
export function presentationFace(family: string, bold: boolean, italic: boolean): BundledFontFace {
  return (
    resolveMetricCompatFace(family, bold, italic) ??
    resolveBundledFamilyFace(family, bold, italic) ??
    resolveLastResortFace(family, bold, italic, "powerpoint")
  );
}

/** The face Excel's cells draw a family with when it is missing: its metric-compatible or bundled face, if any. */
export function sheetFace(family: string, bold: boolean, italic: boolean) {
  return (
    resolveMetricCompatFace(family, bold, italic) ??
    resolveBundledFamilyFace(family, bold, italic) ??
    resolveBundledFamilyFace(family, bold, false) ??
    resolveBundledFamilyFace(family, false, false)
  );
}

/** A bundled face's bytes, served strictly from local packaged assets. */
export function loadFace(face: BundledFontFace) {
  return loadBundledFontBytes(face);
}
